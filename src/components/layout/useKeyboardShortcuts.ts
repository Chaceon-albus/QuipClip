import { useEffect } from "react";
import { exportOrderDialogStore } from "@/components/timeline/exportOrderDialogStore";
import { segmentRenameDialogStore } from "@/components/timeline/segmentRenameDialogStore";
import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import { createSegmentListScope, exportPanelStore } from "@/features/export";
import { frameExportController } from "@/features/frameExport";
import { mediaStore } from "@/features/media";
import { runSaveProjectAction } from "@/features/project/saveAction";
import { openSettingsWindow } from "@/features/settings/settingsWindowClient";
import { timelineStore, timelineViewportStore } from "@/features/timeline";
import { recognizeSpeechDialog } from "@/components/speech/recognizeSpeechDialogPage";
import { subtitleSave } from "@/components/speech/subtitleSavePage";
import { i18n } from "@/i18n";
import { autosavesDialog } from "./autosavesDialogPage";
import { openExportFlow } from "./exportFlowController";
import { readFrameExportSnapshot } from "./frameExportSnapshot";
import { isPageOverlayOpen } from "./nativeContextMenuState";
import { runOpenAction } from "./openAction";
import {
  OPEN_TOOLTIP_SELECTOR,
  resolveShortcut,
  type ShortcutEventTarget,
  type ShortcutKeyEvent,
} from "./keyboardShortcutController";
import { pointerSeekHold } from "./pointerSeekHold";
import { takeOverProgramPlay } from "./programTakeover";
import { getShortcutPlatform } from "./shortcutBindings";
import {
  APPROXIMATE_SHORTCUT_SEEK_OPTIONS,
  planShortcutCommand,
  type ShortcutCommand,
  type ShortcutSnapshot,
} from "./shortcutCommands";
import {
  mediaBySourceOf,
  sequenceMediaStore,
  sequencePlayback,
} from "@/features/sequence";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";

/**
 * One read of each store, so the condition that a plan tests and the call that runs after it
 * come from the same state. The command items of the macOS menu read it too
 * (`useNativeMenuActions`).
 */
export function readShortcutSnapshot(): ShortcutSnapshot {
  return {
    probe: sequenceMediaStore.getState().media?.probe ?? null,
    // The frame steps read the rate of the clip on screen (ADR 052).
    attachedProbe: attachedMediaStore.getState().media?.probe ?? null,
    playback: sequencePlayback.store.getState(),
    timeline: timelineStore.getState(),
    viewport: timelineViewportStore.getState(),
    isTrimDragging: segmentTrimSession.isDragging(),
    isTrimArmed: segmentTrimSession.isPressArmed(),
    // A press, a scrub or a trim on the timeline, or a held frame step button (ADR 074).
    isPointerSeekHeld: pointerSeekHold.isHeld(),
    frameExport: readFrameExportSnapshot(),
    // The fact that a file drop reads (`useFileDropOpen`).
    isImporting: mediaStore.getState().status === "loading",
    // The probes of the sources of the parts of a program play (ADR 074).
    media: mediaBySourceOf(mediaStore.getState()),
  };
}

/**
 * Performs one planned store call. Each case is the call that the matching control makes.
 * The command items of the macOS menu run their command here too (`useNativeMenuActions`), so
 * an action does the same thing from a key and from a menu item.
 */
export function runShortcutCommand(command: ShortcutCommand): void {
  const playback = sequencePlayback.store.getState();
  const timeline = timelineStore.getState();
  switch (command.kind) {
    case "togglePlayback":
      playback.togglePlayback();
      return;
    case "pause":
      // A second Play Segment while the segment plays (ADR 026).
      playback.pause();
      return;
    case "playSegment":
      // Play Segment: seek to the In, play, and stop on the last frame of the segment (ADR 026).
      playback.playSegment(command.inPts, command.outPts);
      return;
    case "playProgram":
      // Play Program or Play Joins (ADR 074), with the list of the parts that the plan made.
      sequencePlayback.startProgramPlay(command.action, command.parts);
      return;
    case "seekNominal":
      // A key repeat is a held step (FrameStepOptions). A menu item plans a single press, so
      // its step is never held.
      playback.seekNominal(command.frames, { held: command.held });
      return;
    case "seekToPts":
      playback.seekToPts(command.pts, command.options);
      return;
    case "seekToFrameIndex":
      // End on the frame grid (ADR 026), and a time jump there, which keeps the playback
      // running (`timeJump.ts`).
      playback.seekToFrameIndex(command.frameIndex, command.options);
      return;
    case "seekApproximate":
      // Home on a source that cannot calibrate, and End on the approximate clock (`planEndSeek`).
      // Both seek on the approximate clock after the anchor, so a request deferred before the
      // anchor keeps that clock (ADR 022). A time jump passes its own options.
      playback.seekApproximate(
        command.seconds,
        command.options ?? APPROXIMATE_SHORTCUT_SEEK_OPTIONS,
      );
      return;
    case "markIn":
      timeline.markIn(command.pts);
      return;
    case "markOut":
      timeline.markOut(command.pts);
      return;
    case "deleteSegment":
      timeline.deleteSelectedSegments();
      return;
    case "renameSegment":
      // The dialog names the segment by its id from here on (ADR 065).
      segmentRenameDialogStore.getState().open(command.segmentId);
      return;
    case "exportOrder":
      // The dialog reads the segments of the export when it opens (ADR 066).
      exportOrderDialogStore.getState().open();
      return;
    case "selectAllSegments":
      timeline.selectAllSegments();
      return;
    case "finishSegment":
      timeline.finishSegment(command.outPts);
      return;
    case "cancelTrim":
      // Escape during the drag trim of a segment edge (ADR 030).
      segmentTrimSession.cancel();
      return;
    case "undo":
      timeline.undo();
      return;
    case "redo":
      timeline.redo();
      return;
    case "openMedia":
      // The Open action, as the Open item of the title bar menu runs it (ADR 072).
      void runOpenAction();
      return;
    case "saveProject":
      // Save or Save As (ADR 072). The action shows the error of a save that failed.
      void runSaveProjectAction(command.mode);
      return;
    case "openAutosaves":
      // The Autosaves dialog (ADR 089), as the Autosaves item of the title bar menu opens it. It
      // does not open while the quit guard takes no request, as the Open action does nothing then.
      autosavesDialog.open();
      return;
    case "export":
      // The call of the Export button of the title bar.
      void openExportFlow({
        setModalOpen: exportPanelStore.getState().setOpen,
        filterName: i18n.t("dialog.videoFilter"),
        audioFilterName: i18n.t("dialog.audioFilter"),
      });
      return;
    case "recognizeSpeech":
      // The Recognize Speech dialog (ADR 085), as the item of the title bar menu opens it. It
      // opens only on macOS.
      recognizeSpeechDialog.open();
      return;
    case "saveSubtitles":
      // Save Subtitles (ADR 085), as the item of the title bar menu and the button of the
      // Recognize Speech dialog start it. It does nothing unless the result is current.
      void subtitleSave.start();
      return;
    case "exportSelectedSegments":
      // The Export action with the list of the selected segments as its scope (ADR 067). The list
      // reads its record here, one time. While a run is active or waits, the setup step is the
      // step of a new export for the queue (`openExportFlow`, ADR 049).
      void openExportFlow({
        setModalOpen: exportPanelStore.getState().setOpen,
        filterName: i18n.t("dialog.videoFilter"),
        audioFilterName: i18n.t("dialog.audioFilter"),
        scope: createSegmentListScope(timeline, command.segmentIds),
      });
      return;
    case "exportFrame":
      // The facts were recorded when the plan accepted the action (ADR 069). The controller
      // opens the save dialog and sends the command.
      void frameExportController.start(command.facts);
      return;
    case "openSettings":
      // The call of the settings button of the status bar. The Settings window is a window
      // of its own, and Rust opens it or brings it forward.
      void openSettingsWindow();
      return;
    case "zoomIn":
      // The calls of the zoom buttons of the timeline. Each one anchors on the playhead when
      // it is in the visible lane, and on the centre of the visible lane otherwise.
      timelineViewportStore.getState().zoomIn();
      return;
    case "zoomOut":
      timelineViewportStore.getState().zoomOut();
      return;
    case "zoomToFit":
      timelineViewportStore.getState().fit();
      return;
  }
}

/** Mounts the window-level shortcut layer for the lifetime of the application. */
export function useKeyboardShortcuts(): void {
  useEffect(() => {
    // The platform does not change while the process runs.
    const platform = getShortcutPlatform();

    const onKeyDown = (event: KeyboardEvent) => {
      let target: ShortcutEventTarget | null = null;
      if (typeof Element !== "undefined" && event.target instanceof Element) {
        const element = event.target;
        target = {
          tagName: element.tagName,
          isContentEditable:
            typeof HTMLElement !== "undefined" && element instanceof HTMLElement
              ? element.isContentEditable
              : false,
          hasAncestorMatching: (selector: string) => element.closest(selector) !== null,
          // A marked container keeps ArrowUp and ArrowDown only while its content is taller
          // than the container, so the browser can scroll it (`isVerticalArrowOwned`).
          closestOverflowsVertically: (selector: string) => {
            const container = element.closest(selector);
            return (
              container !== null && container.scrollHeight > container.clientHeight
            );
          },
        };
      }

      // A modal layer in the document, or a native context menu such as the menu of a timeline
      // segment, which has no element in the document (`isPageOverlayOpen`). Nothing happens
      // while a menu is open (ADR 021).
      const isOverlayOpen = isPageOverlayOpen();
      // A tooltip is not a modal layer, so it does not suppress the layer. It only takes
      // Escape first, so that Radix can close it.
      const isTooltipOpen =
        typeof document !== "undefined" &&
        document.querySelector(OPEN_TOOLTIP_SELECTOR) !== null;

      const shortcutEvent: ShortcutKeyEvent = {
        key: event.key,
        code: event.code,
        repeat: event.repeat,
        isComposing: event.isComposing,
        keyCode: event.keyCode,
        ctrlKey: event.ctrlKey,
        metaKey: event.metaKey,
        altKey: event.altKey,
        shiftKey: event.shiftKey,
        defaultPrevented: event.defaultPrevented,
        target,
        isOverlayOpen,
        isTooltipOpen,
      };

      // One read of each store, so the condition the resolver tests and the call that runs
      // below come from the same state.
      let snapshot = readShortcutSnapshot();

      const resolution = resolveShortcut(shortcutEvent, {
        platform,
        // The user takes the playback from a program play (ADR 074). The end of the run pauses,
        // so the action plans on a new read of the stores, the state that results.
        // Play Program and Play Joins do nothing while a pointer holds a gesture that seeks:
        // the layer takes the key and ends no run, as for an action that a trim locks.
        takeOver: (action) => {
          const takeover = takeOverProgramPlay(
            action,
            sequencePlayback.endProgramPlay,
            snapshot.isPointerSeekHeld === true,
          );
          if (takeover === "ended" || takeover === "done") {
            snapshot = readShortcutSnapshot();
          }
          return takeover === "done" || takeover === "locked";
        },
        isActionAvailable: (action) => planShortcutCommand(action, snapshot) !== null,
      });

      if (!resolution.claimed) {
        return;
      }

      // On macOS the cancel also keeps the key press from the application menu. WKWebView
      // gives a key equivalent back to AppKit only when the page did not cancel it, so a key
      // press that this layer owns never reaches the command items of the menu, and one key
      // press never runs an action twice (see `src-tauri/src/menu.rs`).
      event.preventDefault();
      event.stopPropagation();

      // Claiming a key press means owning it completely. Cancelling the event is not
      // enough on its own: it stops the native operation of a plain button, which
      // happens on the key release, but a library that implements a key in its own
      // React handler never sees that the event was cancelled. Radix opens a dropdown
      // menu from `Enter` and `Space` in exactly such a handler, so without this call
      // one press of Space on a focused menu trigger both started playback and opened
      // the menu. Stopping propagation in the capture phase keeps the event from every
      // handler below, which is what "the layer owns this key" has to mean.
      //
      // The reach is bounded by the suppression rules: a key press inside a dialog, a
      // menu, a list box or a text field is never claimed, so this call never runs
      // there, and every widget of an open overlay keeps its own keys.
      if (resolution.action === null) {
        return;
      }

      // The plan of a frame step reads whether the key press repeats a held key.
      const command = planShortcutCommand(resolution.action, snapshot, {
        repeat: event.repeat,
      });
      if (command !== null) {
        runShortcutCommand(command);
      }
    };

    // Capture on window is the first position in the propagation path, so no handler
    // in between can consume the event first — that starvation is the bug being fixed.
    // Radix registers its Escape handler on document in the capture phase, and React
    // attaches its delegated listeners to the root container, so window capture is
    // ahead of both without depending on registration order.
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => {
      window.removeEventListener("keydown", onKeyDown, { capture: true });
    };
  }, []);
}
