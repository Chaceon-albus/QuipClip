/**
 * The Recognize Speech dialog of the page (ADR 085, "Recognize Speech…"), over the stores of the
 * page. `RecognizeSpeechDialog` shows it, and the command `recognizeSpeech` of the File menus
 * opens it (`runShortcutCommand`).
 */

import { openSettingsWindow } from "@/features/settings/settingsWindowClient";
import { settingsStore, type SettingsStore } from "@/features/settings/store";
import { speechEnginePreferenceStore } from "@/features/speech/enginePreference";
import { speechLanguagePreferenceStore } from "@/features/speech/languagePreference";
import { startSpeechRecognition } from "@/features/speech/recognition/client";
import { recognitionResultStore } from "@/features/speech/result";
import { speechEngineStore } from "@/features/speech/store";
import { getResolvedLanguage } from "@/i18n";
import { isMacOS } from "@/lib/platform";
import {
  readRecognitionDurationNow,
  readRecognitionStoreFacts,
  recognitionRequestOf,
  type RecognitionRequestNow,
} from "./recognitionRequestNow";
import {
  admitRecognition,
  type RecognizeSpeechAdmission,
  type RecognizeSpeechFacts,
} from "./recognizeSpeechAdmission";
import {
  createRecognizeSpeechDialog,
  recognizeSpeechDialogStore,
  type RecognizeSpeechDialog,
  type RecognizeSpeechNow,
} from "./recognizeSpeechDialogController";

/** The admission of `request` with the other facts of `facts`. */
export function admissionOfRequest(
  request: RecognitionRequestNow,
  facts: Omit<RecognizeSpeechFacts, "segmentCount" | "preset" | "hasRequest">,
): RecognizeSpeechAdmission {
  return admitRecognition({
    ...facts,
    segmentCount: request.segmentCount,
    preset: request.presetState,
    hasRequest: request.scope !== null && request.pieces !== null,
  });
}

/** The admission, the request and the duration of the stores of the page now. */
export function readRecognizeSpeechNow(): RecognizeSpeechNow {
  const request = recognitionRequestOf(readRecognitionStoreFacts());
  const admission = admissionOfRequest(request, {
    engines: speechEngineStore.getState(),
    engineChoice: speechEnginePreferenceStore.getState().engine,
    storedLanguage: speechLanguagePreferenceStore.getState().language,
    interfaceLanguage: getResolvedLanguage(),
  });
  return { admission, request, duration: readRecognitionDurationNow() };
}

/**
 * Reads the settings of `settings` when it has no settings document, with the one rule of the
 * store for a caller that needs a document (`loadSettingsIfMissing`). The open step of Export
 * uses the same rule, so while a read runs, neither caller starts a second read.
 *
 * The store gets a document from two sources: its own reads, and the documents that another
 * window writes (`adoptExternal`, for `settings:changed`). It has no document before the first of
 * these, and none after a read that failed when no document came from another window during that
 * read. Each open of the dialog then reads the settings again.
 *
 * The dialog shows a failure only while the store has no document (`recognitionPresetStateOf`). A
 * document that came from another window during a read that failed stays, and the dialog uses it.
 */
export function loadSettingsWhenMissing(
  settings: Pick<SettingsStore, "getState">,
): void {
  // A failed read stays in the state of the store, which the dialog reads.
  settings
    .getState()
    .loadSettingsIfMissing()
    .catch(() => undefined);
}

/** The Recognize Speech dialog of the page. */
export const recognizeSpeechDialog: RecognizeSpeechDialog = createRecognizeSpeechDialog(
  {
    store: recognizeSpeechDialogStore,
    isSupported: isMacOS,
    readNow: readRecognizeSpeechNow,
    loadMissingSettings: () => {
      loadSettingsWhenMissing(settingsStore);
    },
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
  },
);
