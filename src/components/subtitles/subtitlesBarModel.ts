/**
 * The buttons of the bar of the subtitle window (ADR 094, "The bar of the subtitle window"; ADR 111,
 * "The four states"; ADR 091, "The list follows the current subtitle"). The button of the guide in the
 * place of an empty list does the same as Recognize Speech… (`subtitlesContentModel.ts`).
 *
 * - Recognize Speech… is enabled while a video on the timeline has an audio track that a recognition can
 *   read. With one video, a click asks for its recognition. With more videos, the button opens a menu with
 *   their names, where the item of a video with no such track is disabled.
 * - Import… is enabled while the timeline has a video. With one video, a click starts the import. With
 *   more videos, the button opens a menu with their names.
 * - Export is enabled while a video on the timeline has a subtitle, and it opens a menu: Edited Video
 *   (SRT)…, and then the two items Original Video of each video that has a subtitle. With more than one
 *   video on the timeline, the name of the video is above its two items.
 * - The three are disabled while an import or an export runs. The bar keeps its form then, so nothing
 *   in it moves.
 * - `canGoToCurrentTime` says when Go to Current Time is enabled. That button only scrolls the list, so an
 *   import or an export does not disable it.
 *
 * The module is pure.
 */

import type { SubtitleVideo } from "@/features/speech/subtitlesWindow";

/** The menu of one of the three buttons, or `guide` for the menu of the button of the guide. */
export type SubtitlesBarMenu = "recognize" | "import" | "export" | "guide";

/**
 * What a click on a button for one video does: it acts on the one video of the timeline, or it opens the
 * menu with the videos. Null with no video.
 */
export type SubtitleVideoChoice =
  | { readonly kind: "video"; readonly video: SubtitleVideo }
  | { readonly kind: "menu"; readonly videos: readonly SubtitleVideo[] }
  | null;

/** The items Original Video (SRT)… and Original Video (JSON)… of one video. */
export interface OriginalVideoItems {
  readonly sourceId: string;
  /** The name above the two items, or null with one video on the timeline. */
  readonly name: string | null;
}

/** What the bar shows. */
export interface SubtitlesBarView {
  readonly canRecognize: boolean;
  readonly canImport: boolean;
  /** What a click on Recognize Speech… and on Import… does. */
  readonly videoChoice: SubtitleVideoChoice;
  readonly canExport: boolean;
  readonly originalVideos: readonly OriginalVideoItems[];
}

/** The bar for the videos of the timeline. `isRunning` says that an import or an export runs. */
export function presentSubtitlesBar(
  videos: readonly SubtitleVideo[],
  isRunning: boolean,
): SubtitlesBarView {
  const originalVideos = videos
    .filter((video) => video.hasSubtitles)
    .map(({ sourceId, name }) => ({ sourceId, name: videos.length > 1 ? name : null }));
  return {
    canRecognize: !isRunning && videos.some((video) => video.canRecognize),
    canImport: !isRunning && videos.length > 0,
    videoChoice:
      videos.length > 1
        ? { kind: "menu", videos }
        : videos.length === 1
          ? { kind: "video", video: videos[0] }
          : null,
    canExport: !isRunning && originalVideos.length > 0,
    originalVideos,
  };
}

/**
 * True while Go to Current Time is enabled: there is a current subtitle, and the list does not follow it.
 * While a field is open, the list stays at the field (ADR 095, "The playback and the list"), so the button
 * is disabled then.
 */
export function canGoToCurrentTime({
  current,
  follows,
  field,
}: {
  readonly current: number | null;
  readonly follows: boolean;
  readonly field: object | null;
}): boolean {
  return current !== null && !follows && field === null;
}

/** The most characters of the end of a name that `nameParts` keeps. */
const NAME_END_LENGTH = 14;

/**
 * `name` in two parts, for a line that shortens the first one: the end of a name has the extension of
 * the file, and the text that tells two videos with the same file name apart (`videoLabelText`). The
 * two parts together are the name. A short name has no second part.
 */
export function nameParts(name: string): readonly [start: string, end: string] {
  // The parts of the array are code points, so the cut divides no surrogate pair.
  const characters = Array.from(name);
  if (characters.length <= 2 * NAME_END_LENGTH) {
    return [name, ""];
  }
  const cut = characters.length - NAME_END_LENGTH;
  return [characters.slice(0, cut).join(""), characters.slice(cut).join("")];
}
