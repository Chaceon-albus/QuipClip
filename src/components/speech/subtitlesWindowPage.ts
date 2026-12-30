/**
 * The subtitle window of the page of the main window (ADR 091), over the stores of the page. The
 * Subtitles button of the transport bar opens it, and `useSubtitlesWindow` passes the jumps of the
 * window to it.
 */

import type { StoreApi } from "zustand/vanilla";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { resolveTimecodeDisplay } from "@/features/playback/timecodeDisplay";
import { sequenceMediaStore } from "@/features/sequence/media";
import { sequencePlayback } from "@/features/sequence/playback";
import { timecodePreferenceStore } from "@/features/settings/timecodePreference";
import { recognitionResultStore } from "@/features/speech/result/store";
import {
  openSubtitlesWindow,
  setCurrentSubtitle,
  updateSubtitlesWindow,
  type SubtitlesRecognition,
} from "@/features/speech/subtitlesWindow";
import { timelineStore } from "@/features/timeline/store";
import { i18n } from "@/i18n";
import { isSystemFileDialogOpen } from "@/lib/systemFileDialog";
import { isPageOverlayOpen } from "@/components/layout/nativeContextMenuState";
import { subtitleTextStore } from "@/components/preview/subtitleTextStore";
import { recognizeSpeechDialogStore } from "./recognizeSpeechDialogController";
import { recognitionStepOf } from "./recognizeSpeechPresenter";
import {
  subtitleListFactsOf,
  type SubtitleListFacts,
  type TranslateVideoLabel,
} from "./subtitlesWindowList";
import {
  createSubtitlesWindowSender,
  type SubtitlesWindowSender,
} from "./subtitlesWindowSender";

/** The facts of the list of the subtitles, from the stores of the page. */
export function readSubtitleListFacts(): SubtitleListFacts {
  const { clips, virtual } = timelineStore.getState();
  return subtitleListFactsOf(
    {
      clips,
      virtual,
      sources: mediaStore.getState().sources,
      audioOverrides: audioOverrideStore.getState().overrides,
      results: recognitionResultStore.getState().results,
      // The format of the ruler (`TimelinePanel`).
      display: resolveTimecodeDisplay(
        timecodePreferenceStore.getState().format,
        sequenceMediaStore.getState().media?.probe,
      ),
    },
    i18n.t as TranslateVideoLabel,
  );
}

/** Calls `listener` after each change of `field` of `store`. */
function follow<T>(
  store: StoreApi<T>,
  field: (state: T) => unknown,
  listener: () => void,
): () => void {
  return store.subscribe((state, previous) => {
    if (!Object.is(field(state), field(previous))) {
      listener();
    }
  });
}

/** Calls `listener` after each change of the state that `readSubtitleListFacts` reads. */
export function subscribeToSubtitleListFacts(listener: () => void): () => void {
  // The names of the videos can hold a text of the catalog (`videoLabelText`).
  i18n.on("languageChanged", listener);
  const releases = [
    () => i18n.off("languageChanged", listener),
    follow(timelineStore, (state) => state.clips, listener),
    follow(timelineStore, (state) => state.virtual, listener),
    follow(mediaStore, (state) => state.sources, listener),
    follow(audioOverrideStore, (state) => state.overrides, listener),
    follow(recognitionResultStore, (state) => state.results, listener),
    follow(timecodePreferenceStore, (state) => state.format, listener),
    follow(sequenceMediaStore, (state) => state.media, listener),
  ];
  return () => {
    for (const release of releases) {
      release();
    }
  };
}

/** The recognition that runs or ends now, for the subtitle window, or null with none (ADR 111). */
export function readSubtitlesRecognition(): SubtitlesRecognition | null {
  const { phase, target } = recognizeSpeechDialogStore.getState();
  const step = recognitionStepOf(phase);
  return step === null ? null : { name: target?.name ?? "", ...step };
}

/**
 * Calls `listener` after each change of the facts of the list, of the current cue and of the
 * recognition. A frame with the same cue is no change (`subtitleTextStore`).
 */
export function subscribeToSubtitlesWindowState(listener: () => void): () => void {
  const releases = [
    subscribeToSubtitleListFacts(listener),
    follow(subtitleTextStore, (state) => state.current, listener),
    follow(recognizeSpeechDialogStore, (state) => state.phase, listener),
  ];
  return () => {
    for (const release of releases) {
      release();
    }
  };
}

let lastRevision = 0;

/**
 * The revision of the next list: microseconds since the Unix epoch, or one more than the last
 * revision when that is higher, so it always rises (ADR 091, as ADR 085).
 */
export function nextSubtitleListRevision(now: () => number = Date.now): number {
  lastRevision = Math.max(Math.floor(now() * 1000), lastRevision + 1);
  return lastRevision;
}

/**
 * True while the page takes a jump or an action of the subtitle window. A dialog, a menu and a
 * file dialog of the system block them, as they block an item of the macOS menu
 * (`runNativeMenuAction`).
 */
export function takesSubtitlesWindowInput(): boolean {
  return !isPageOverlayOpen() && !isSystemFileDialogOpen();
}

/** The sender of the lists and of the current rows of the page, and the receiver of the jumps. */
export const subtitlesWindow: SubtitlesWindowSender = createSubtitlesWindowSender({
  readFacts: readSubtitleListFacts,
  readCurrentCue: () => subtitleTextStore.getState().current,
  readRecognition: readSubtitlesRecognition,
  subscribe: subscribeToSubtitlesWindowState,
  open: (list) => openSubtitlesWindow(list),
  update: (list) => updateSubtitlesWindow(list),
  sendCurrent: (current) => setCurrentSubtitle(current),
  nextRevision: () => nextSubtitleListRevision(),
  canJump: takesSubtitlesWindowInput,
  // A video that plays keeps playing, as for a time jump (`timeJump.ts`).
  seek: (clipId, target) => {
    sequencePlayback.seekToClipTime(clipId, target, { keepPlaying: true });
  },
});
