/**
 * The Recognize Speech dialog of the page (ADR 085, "Recognize Speech…", and ADR 091, "The
 * recognition of one video"), over the stores of the page. `RecognizeSpeechDialog` shows it, and
 * the item Recognize Speech… of the menu of a clip opens it (`ClipLayer`).
 */

import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { openSettingsWindow } from "@/features/settings/settingsWindowClient";
import { timecodePreferenceStore } from "@/features/settings/timecodePreference";
import { speechEnginePreferenceStore } from "@/features/speech/enginePreference";
import { speechLanguagePreferenceStore } from "@/features/speech/languagePreference";
import { startSpeechRecognition } from "@/features/speech/recognition/client";
import { recognitionResultStore } from "@/features/speech/result/store";
import { speechEngineStore } from "@/features/speech/store";
import { timelineStore } from "@/features/timeline/store";
import { getResolvedLanguage } from "@/i18n";
import { isSpeechPlatform } from "@/lib/platform";
import { admitRecognition } from "./recognizeSpeechAdmission";
import {
  createRecognizeSpeechDialog,
  recognizeSpeechDialogStore,
  type RecognizeSpeechDialog,
  type RecognizeSpeechNow,
} from "./recognizeSpeechDialogController";
import { recognizeSpeechVideoOf } from "./recognizeSpeechVideo";
import { saveSubtitlesDialog } from "./saveSubtitlesDialogPage";

/** True when a clip of `clips` has the source `sourceId`. */
export function hasClipOfSource(
  clips: readonly { readonly sourceId: string }[],
  sourceId: string,
): boolean {
  return clips.some((clip) => clip.sourceId === sourceId);
}

/** The admission and the video of the source `sourceId` in the stores of the page now. */
export function readRecognizeSpeechNow(sourceId: string): RecognizeSpeechNow {
  const video = recognizeSpeechVideoOf(
    sourceId,
    mediaStore.getState().sources[sourceId],
    audioOverrideStore.getState().overrides[sourceId],
    timecodePreferenceStore.getState().format,
  );
  const admission = admitRecognition({
    onTimeline: hasClipOfSource(timelineStore.getState().clips, sourceId),
    hasLength: video !== null,
    engines: speechEngineStore.getState(),
    engineChoice: speechEnginePreferenceStore.getState().engine,
    storedLanguage: speechLanguagePreferenceStore.getState().language,
    interfaceLanguage: getResolvedLanguage(),
  });
  return { admission, video };
}

/** The Recognize Speech dialog of the page. */
export const recognizeSpeechDialog: RecognizeSpeechDialog = createRecognizeSpeechDialog(
  {
    store: recognizeSpeechDialogStore,
    isSupported: isSpeechPlatform,
    readNow: readRecognizeSpeechNow,
    refreshEngines: () => {
      // A failed read stays in the state of the store, which the dialog reads. The promise rejects
      // only when a listener of the store throws.
      speechEngineStore
        .getState()
        .refresh()
        .catch(() => undefined);
    },
    results: recognitionResultStore,
    start: (scope, engine, language, handlers) =>
      startSpeechRecognition(scope, engine, language, handlers),
    storeLanguage: (language) => {
      speechLanguagePreferenceStore.getState().setLanguage(language);
    },
    openSpeechSettings: () => {
      void openSettingsWindow("speech");
    },
    openSaveSubtitles: (sourceId) => {
      saveSubtitlesDialog.open(sourceId);
    },
  },
);
