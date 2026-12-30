/**
 * The requests of the subtitle window over the stores of the page of the main window (ADR 094, "The
 * requests to the main window"; ADR 095; ADR 111). `useSubtitlesWindow` passes the number of each request to
 * it.
 */

import { nativeContextMenuState } from "@/components/layout/nativeContextMenuState";
import { focusCurrentWindow, quitGuard } from "@/components/layout/quitGuardController";
import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { settingsStore } from "@/features/settings/store";
import { readPieceStarts } from "@/features/speech/pieceStarts/client";
import { recognitionResultStore } from "@/features/speech/result/store";
import {
  answerSubtitlesRequest,
  takeSubtitlesRequest,
} from "@/features/speech/subtitlesWindow";
import { timelineStore } from "@/features/timeline/store";
import { isSpeechPlatform } from "@/lib/platform";
import { isSystemFileDialogOpen } from "@/lib/systemFileDialog";
import { loadSettingsWhenMissing } from "./editedVideoRequest";
import { recognizeSpeechDialog } from "./recognizeSpeechDialogPage";
import { presentRecognizeSpeechMenuItem } from "./recognizeSpeechPresenter";
import {
  recognizedAudioNow,
  recognizeSpeechDialogStore,
} from "./recognizeSpeechDialogController";
import { readEditedVideoName, readSaveSubtitlesOffer } from "./saveSubtitlesDialogPage";
import { subtitlesWindow, takesSubtitlesWindowInput } from "./subtitlesWindowPage";
import {
  createSubtitlesWindowRequests,
  type RecognizableVideo,
  type SubtitlesWindowRequests,
  type TimelineVideo,
} from "./subtitlesWindowRequests";

/**
 * The video of the source `sourceId` in the stores of the page now, or null when no clip on the
 * timeline has the source.
 */
export function readTimelineVideo(sourceId: string): TimelineVideo | null {
  const media = mediaStore.getState().sources[sourceId];
  const isOnTimeline = timelineStore
    .getState()
    .clips.some((clip) => clip.sourceId === sourceId);
  return isOnTimeline && media !== undefined
    ? { media, override: audioOverrideStore.getState().overrides[sourceId] }
    : null;
}

/** The video of the clip `clipId` in the stores of the page now, or null with no such clip. */
export function readClipVideo(clipId: string): TimelineVideo | null {
  const clip = timelineStore.getState().clips.find(({ id }) => id === clipId);
  return clip === undefined ? null : readTimelineVideo(clip.sourceId);
}

/**
 * The file of the source `sourceId` for the Recognize Speech dialog, or null when no clip on the timeline
 * has the source. The target names the first clip of the file. When the dialog closes and the element that
 * had the focus is gone, the menu of that clip can take the focus. The file has audio when the item
 * Recognize Speech… of that menu is enabled.
 */
export function readRecognizableVideo(sourceId: string): RecognizableVideo | null {
  const clip = timelineStore
    .getState()
    .clips.find((other) => other.sourceId === sourceId);
  const media = mediaStore.getState().sources[sourceId];
  if (clip === undefined || media === undefined) {
    return null;
  }
  const override = audioOverrideStore.getState().overrides[sourceId];
  return {
    target: { sourceId, clipId: clip.id, name: media.fileName },
    hasAudio: presentRecognizeSpeechMenuItem(isSpeechPlatform(), media, override)
      .enabled,
  };
}

/**
 * True while the page takes an edit of a subtitle (ADR 095, "When the main window takes an edit").
 * It takes none:
 *
 * - while it takes no jump and no action of the subtitle window (`takesSubtitlesWindowInput`);
 * - while a drag trims the edge of a segment, because Undo does nothing then (ADR 030);
 * - while the quit guard runs a quit, the open of a project, Continue or Clear Timeline. So no edit
 *   comes between the question about the work to lose and the loss, also in a step of the guard that
 *   shows no dialog.
 *
 * The Recognize Speech dialog opens for the subtitle window at the same times (ADR 111).
 */
export function takesSubtitleEdit(): boolean {
  return (
    takesSubtitlesWindowInput() &&
    !segmentTrimSession.isDragging() &&
    quitGuard.canOpen()
  );
}

/** The open dialogs and menus of the page. A list box belongs to the dialog that has its field. */
const DIALOGS_AND_MENUS = ["dialog", "alertdialog", "menu"]
  .map((role) => `[role="${role}"]:not([data-state="closed"])`)
  .join(",");

/**
 * True while nothing is over the open Recognize Speech dialog: no other dialog, such as the question of a
 * quit, no menu, no file dialog of the system, and no step of the quit guard.
 */
export function isRecognizeSpeechOnTop(): boolean {
  return (
    quitGuard.canOpen() &&
    !isSystemFileDialogOpen() &&
    !nativeContextMenuState.isOpen() &&
    (typeof document === "undefined" ||
      document.querySelectorAll(DIALOGS_AND_MENUS).length <= 1)
  );
}

/** The server of the requests of the page. */
export const subtitlesWindowRequests: SubtitlesWindowRequests =
  createSubtitlesWindowRequests({
    take: (number) => takeSubtitlesRequest(number),
    answer: (number, answer) => answerSubtitlesRequest(number, answer),
    loadSettings: () => loadSettingsWhenMissing(settingsStore),
    readOffer: readSaveSubtitlesOffer,
    readEditedVideoName,
    readStarts: (request) => readPieceStarts(request),
    readVideo: readTimelineVideo,
    readClipVideo,
    takesEdit: takesSubtitleEdit,
    sendList: subtitlesWindow.sendNow,
    readRecognizedAudio: () =>
      recognizedAudioNow(recognizeSpeechDialogStore.getState()),
    isRecognizeSpeechOnTop,
    recognizeSpeech: recognizeSpeechDialog,
    readRecognizable: readRecognizableVideo,
    bringForward: focusCurrentWindow,
    results: recognitionResultStore,
  });
