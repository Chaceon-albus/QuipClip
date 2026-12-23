/**
 * The requests of the subtitle window over the stores of the page of the main window (ADR 094, "The
 * requests to the main window"). `useSubtitlesWindow` passes the number of each request to it.
 */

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
    readRecognizedAudio: () =>
      recognizedAudioNow(recognizeSpeechDialogStore.getState()),
    results: recognitionResultStore,
  });
