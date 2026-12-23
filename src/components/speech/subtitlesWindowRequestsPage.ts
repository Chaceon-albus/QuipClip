/**
 * The requests of the subtitle window over the stores of the page of the main window (ADR 094, "The
 * requests to the main window"; ADR 095). `useSubtitlesWindow` passes the number of each request to
 * it.
 */

import { quitGuard } from "@/components/layout/quitGuardController";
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
import { loadSettingsWhenMissing } from "./editedVideoRequest";
import {
  recognizedAudioNow,
  recognizeSpeechDialogStore,
} from "./recognizeSpeechDialogController";
import { readEditedVideoName, readSaveSubtitlesOffer } from "./saveSubtitlesDialogPage";
import { subtitlesWindow, takesSubtitlesWindowInput } from "./subtitlesWindowPage";
import {
  createSubtitlesWindowRequests,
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
 * True while the page takes an edit of a subtitle (ADR 095, "When the main window takes an edit").
 * It takes none:
 *
 * - while it takes no jump and no action of the subtitle window (`takesSubtitlesWindowInput`);
 * - while a drag trims the edge of a segment, because Undo does nothing then (ADR 030);
 * - while the quit guard runs a quit, the open of a project, Continue or Clear Timeline. So no edit
 *   comes between the question about the work to lose and the loss, also in a step of the guard that
 *   shows no dialog.
 */
export function takesSubtitleEdit(): boolean {
  return (
    takesSubtitlesWindowInput() &&
    !segmentTrimSession.isDragging() &&
    quitGuard.canOpen()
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
    results: recognitionResultStore,
  });
