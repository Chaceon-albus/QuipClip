/**
 * Save Subtitles of the page (ADR 085, "Save Subtitles…"), over the stores of the page. The
 * command `saveSubtitles` of the File menus (`runShortcutCommand`) and the button Save
 * Subtitles… of `RecognizeSpeechDialog` start it, and `SubtitleSaveErrorDialog` shows its
 * failure.
 */

import { mediaStore } from "@/features/media";
import { projectStore } from "@/features/project/store";
import { recognitionResultStore, resultNumberOf } from "@/features/speech/result/store";
import { saveSubtitles } from "@/features/speech/subtitles/client";
import {
  suggestedSubtitleFileName,
  type SubtitleNameFacts,
} from "@/features/speech/subtitles/fileName";
import { timelineStore } from "@/features/timeline";
import { isMacOS } from "@/lib/platform";
import { trackSystemFileDialog } from "@/lib/systemFileDialog";
import { readRecognitionScopeNow } from "./recognitionRequestNow";
import {
  createSubtitleSave,
  subtitleSaveStore,
  type SubtitleSave,
} from "./subtitleSaveController";

/** The facts of the suggested name in the stores of the page now. */
export function readSubtitleNameFacts(): SubtitleNameFacts {
  const { file, proposedPath } = projectStore.getState();
  const first = timelineStore.getState().clips[0];
  const source =
    first === undefined ? undefined : mediaStore.getState().sources[first.sourceId];
  return {
    projectFileName: file?.name ?? null,
    proposedPath,
    firstSourceFileName: source?.fileName ?? null,
  };
}

/** Save Subtitles of the page. */
export const subtitleSave: SubtitleSave = createSubtitleSave({
  store: subtitleSaveStore,
  isSupported: isMacOS,
  readResult: () => {
    const state = recognitionResultStore.getState();
    return { result: state.result, resultNumber: resultNumberOf(state) };
  },
  readScope: readRecognitionScopeNow,
  readSuggestedName: () => suggestedSubtitleFileName(readSubtitleNameFacts()),
  // Rust opens the save dialog of the system, so the call counts as an open file dialog: the
  // items of the macOS application menu that send their action to this page do nothing until it
  // ends.
  save: (request) => trackSystemFileDialog(() => saveSubtitles(request)),
});
