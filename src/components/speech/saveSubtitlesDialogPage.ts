/**
 * The Save Subtitles dialog of the page (ADR 091, "Save Subtitles"), over the stores of the page.
 * `SaveSubtitlesDialog` shows it. The command `saveSubtitles` of the File menus
 * (`runShortcutCommand`) and the button Save Subtitles… of `RecognizeSpeechDialog` open it.
 */

import { useMemo } from "react";
import { useStore } from "zustand";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { settingsStore } from "@/features/settings/store";
import { readPieceStarts } from "@/features/speech/pieceStarts/client";
import { recognitionResultStore } from "@/features/speech/result/store";
import { saveSubtitles } from "@/features/speech/subtitles/client";
import { suggestedSubtitleFileName } from "@/features/speech/subtitles/fileName";
import { timelineStore } from "@/features/timeline/store";
import { isSpeechPlatform } from "@/lib/platform";
import { trackSystemFileDialog } from "@/lib/systemFileDialog";
import {
  loadSettingsWhenMissing,
  readEditedVideoNow,
  readSubtitleNameFacts,
  useEditedVideoNow,
} from "./editedVideoRequest";
import {
  createSaveSubtitlesDialog,
  saveSubtitlesDialogStore,
  type SaveSubtitlesDialog,
} from "./saveSubtitlesDialogController";
import {
  editedVideoChoiceOf,
  subtitledVideosOf,
  type SaveSubtitlesOffer,
  type SubtitledVideo,
} from "./saveSubtitlesModel";

/** The videos on the timeline of the page that have a result with a cue now. */
export function readSubtitledVideos(): SubtitledVideo[] {
  return subtitledVideosOf({
    clips: timelineStore.getState().clips,
    sources: mediaStore.getState().sources,
    audioOverrides: audioOverrideStore.getState().overrides,
    results: recognitionResultStore.getState().results,
  });
}

/** The videos of `readSubtitledVideos`, for a component that follows the stores. */
export function useSubtitledVideos(): readonly SubtitledVideo[] {
  const clips = useStore(timelineStore, (state) => state.clips);
  const sources = useStore(mediaStore, (state) => state.sources);
  const audioOverrides = useStore(audioOverrideStore, (state) => state.overrides);
  const results = useStore(recognitionResultStore, (state) => state.results);
  return useMemo(
    () => subtitledVideosOf({ clips, sources, audioOverrides, results }),
    [clips, sources, audioOverrides, results],
  );
}

/** What Save Subtitles can save now, from the stores of the page. */
export function readSaveSubtitlesOffer(): SaveSubtitlesOffer {
  const videos = readSubtitledVideos();
  return { editedVideo: editedVideoChoiceOf(readEditedVideoNow(), videos), videos };
}

/** The offer of `readSaveSubtitlesOffer`, for a component that follows the stores. */
export function useSaveSubtitlesOffer(): SaveSubtitlesOffer {
  const videos = useSubtitledVideos();
  const edited = useEditedVideoNow();
  return useMemo(
    () => ({ editedVideo: editedVideoChoiceOf(edited, videos), videos }),
    [edited, videos],
  );
}

/** The name that the save dialog of the system suggests for the edited video now, or null. */
export function readEditedVideoName(): string | null {
  return suggestedSubtitleFileName(readSubtitleNameFacts());
}

/** The Save Subtitles dialog of the page. */
export const saveSubtitlesDialog: SaveSubtitlesDialog = createSaveSubtitlesDialog({
  store: saveSubtitlesDialogStore,
  isSupported: isSpeechPlatform,
  loadSettings: () => {
    void loadSettingsWhenMissing(settingsStore);
  },
  readOffer: readSaveSubtitlesOffer,
  readEditedVideoName,
  readStarts: (request) => readPieceStarts(request),
  // Rust opens the save dialog of the system, so the call counts as an open file dialog: the
  // items of the macOS application menu that send their action to this page do nothing until it
  // ends.
  save: (request) => trackSystemFileDialog(() => saveSubtitles(request)),
});
