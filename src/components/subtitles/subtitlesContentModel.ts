/**
 * What the subtitle window shows below its bar (ADR 091, "The subtitle window"; ADR 111, "The four
 * states"): the list, or one of these in its place.
 *
 * - `text`: one sentence, when the page could not read the list, or when the timeline has no video.
 * - `progress`: the recognition that runs, while no video on the timeline has a subtitle.
 * - `guide`: with no recognition, a title, a sentence, and the button that asks for a recognition. When no
 *   video on the timeline has audio, the sentence says so, and there is no button.
 *
 * The list stays during a recognition, because the user can read it. The functions return catalog keys,
 * and do not call the i18n runtime (ADR 011).
 *
 * The module is pure.
 */

import type {
  SubtitleVideo,
  SubtitlesRecognition,
  SubtitlesRecognitionStep,
} from "@/features/speech/subtitlesWindow";

/** The title of the progress for each step of a recognition. */
export const RECOGNITION_STEP_KEYS = {
  starting: "subtitlesWindow.recognition.starting",
  readingAudio: "subtitlesWindow.recognition.readingAudio",
  checkingAudio: "subtitlesWindow.recognition.checkingAudio",
  recognizing: "subtitlesWindow.recognition.recognizing",
  canceling: "subtitlesWindow.recognition.canceling",
} as const satisfies Record<SubtitlesRecognitionStep, string>;

/** What the window shows below its bar. */
export type SubtitlesContent =
  /**
   * Nothing, before the first list, and before the main window said whether a recognition runs. So the
   * window does not say for a moment that it has no subtitle.
   */
  | { readonly kind: "loading" }
  | { readonly kind: "rows" }
  | {
      readonly kind: "text";
      readonly key: "subtitlesWindow.readFailed" | "subtitlesWindow.empty.noVideo";
    }
  | { readonly kind: "progress"; readonly recognition: SubtitlesRecognition }
  | {
      readonly kind: "guide";
      readonly key: "subtitlesWindow.guide.recognize" | "subtitlesWindow.guide.noAudio";
      /** True when the guide has the button Recognize Speech…. */
      readonly offersRecognition: boolean;
    };

/** The facts that the content depends on. */
export interface SubtitlesContentFacts {
  /** The phase of the page (`SubtitlesWindowState`). */
  readonly phase: "loading" | "list" | "unread";
  readonly rowCount: number;
  /** The videos of the timeline. */
  readonly videos: readonly SubtitleVideo[];
  /** The recognition that runs, or null. `unknown` before the first message of the main window. */
  readonly recognition: SubtitlesRecognition | "unknown" | null;
}

/** What the window shows for `facts`. */
export function presentSubtitlesContent({
  phase,
  rowCount,
  videos,
  recognition,
}: SubtitlesContentFacts): SubtitlesContent {
  if (phase === "loading") {
    return { kind: "loading" };
  }
  if (phase === "unread") {
    return { kind: "text", key: "subtitlesWindow.readFailed" };
  }
  if (rowCount > 0) {
    return { kind: "rows" };
  }
  if (videos.length === 0) {
    return { kind: "text", key: "subtitlesWindow.empty.noVideo" };
  }
  if (recognition === "unknown") {
    return { kind: "loading" };
  }
  if (recognition !== null) {
    return { kind: "progress", recognition };
  }
  const offersRecognition = videos.some((video) => video.canRecognize);
  return {
    kind: "guide",
    key: offersRecognition
      ? "subtitlesWindow.guide.recognize"
      : "subtitlesWindow.guide.noAudio",
    offersRecognition,
  };
}
