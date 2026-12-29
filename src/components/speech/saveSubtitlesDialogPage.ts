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
  type EditedVideoNow,
} from "./editedVideoRequest";
import {
  createSaveSubtitlesDialog,
  isSaveSubtitlesDialogOpen,
  saveSubtitlesDialogStore,
  type SaveSubtitlesDialog,
} from "./saveSubtitlesDialogController";
import {
  editedVideoChoiceOf,
  sourceResultsOf,
  subtitledVideosOf,
  type SaveSubtitlesOffer,
  type SubtitledVideo,
  type SubtitledVideoFacts,
} from "./saveSubtitlesModel";

function readSubtitledVideoFacts(): SubtitledVideoFacts {
  return {
    clips: timelineStore.getState().clips,
    sources: mediaStore.getState().sources,
    audioOverrides: audioOverrideStore.getState().overrides,
    results: recognitionResultStore.getState().results,
  };
}

function useSubtitledVideoFacts(): SubtitledVideoFacts {
  const clips = useStore(timelineStore, (state) => state.clips);
  const sources = useStore(mediaStore, (state) => state.sources);
  const audioOverrides = useStore(audioOverrideStore, (state) => state.overrides);
  const results = useStore(recognitionResultStore, (state) => state.results);
  return useMemo(
    () => ({ clips, sources, audioOverrides, results }),
    [clips, sources, audioOverrides, results],
  );
}

/** The videos on the timeline of the page that have a result with a cue now. */
export function readSubtitledVideos(): SubtitledVideo[] {
  return subtitledVideosOf(readSubtitledVideoFacts());
}

/** The videos of `readSubtitledVideos`, for a component that follows the stores. */
export function useSubtitledVideos(): readonly SubtitledVideo[] {
  const facts = useSubtitledVideoFacts();
  return useMemo(() => subtitledVideosOf(facts), [facts]);
}

/** What Save Subtitles can save with `facts` and the edited video `edited`, from one moment. */
function offerOf(
  facts: SubtitledVideoFacts,
  edited: EditedVideoNow,
): SaveSubtitlesOffer {
  return {
    editedVideo: editedVideoChoiceOf(edited, sourceResultsOf(facts)),
    videos: subtitledVideosOf(facts),
  };
}

/** What Save Subtitles can save now, from the stores of the page. */
export function readSaveSubtitlesOffer(): SaveSubtitlesOffer {
  return offerOf(readSubtitledVideoFacts(), readEditedVideoNow());
}

/** The offer of `readSaveSubtitlesOffer`, for a component that follows the stores. */
export function useSaveSubtitlesOffer(): SaveSubtitlesOffer {
  const facts = useSubtitledVideoFacts();
  const edited = useEditedVideoNow();
  return useMemo(() => offerOf(facts, edited), [facts, edited]);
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
  noteExport: (exported) => {
    recognitionResultStore.getState().noteExport(exported);
  },
});

// A recognition behind the editor can end while the dialog is open, and so can an import of the
// subtitle window. The new result changes no selection that the dialog can keep (ADR 110).
recognitionResultStore.subscribe(({ results }, previous) => {
  if (
    results === previous.results ||
    !isSaveSubtitlesDialogOpen(saveSubtitlesDialogStore.getState())
  ) {
    return;
  }
  const facts = readSubtitledVideoFacts();
  const edited = readEditedVideoNow();
  saveSubtitlesDialog.resultsChanged(
    offerOf({ ...facts, results: previous.results }, edited),
    offerOf({ ...facts, results }, edited),
  );
});
