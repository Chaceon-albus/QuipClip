/**
 * The two buttons of the bar of the subtitle window (ADR 094, "The bar of the subtitle window").
 *
 * - Import… is enabled while the timeline has a video. With one video, a click starts the import. With
 *   more videos, the button opens a menu with their names.
 * - Export is enabled while a video on the timeline has a subtitle, and it opens a menu: Edited Video
 *   (SRT)…, and then the two items Original Video of each video that has a subtitle. With more than one
 *   video on the timeline, the name of the video is above its two items.
 * - The two are disabled while an import or an export runs. The bar keeps its form then, so nothing
 *   in it moves.
 *
 * The module is pure.
 */

import type { SubtitleVideo } from "@/features/speech/subtitlesWindow";

/** The menu of one of the two buttons. */
export type SubtitlesBarMenu = "import" | "export";

/** The items Original Video (SRT)… and Original Video (JSON)… of one video. */
export interface OriginalVideoItems {
  readonly sourceId: string;
  /** The name above the two items, or null with one video on the timeline. */
  readonly name: string | null;
}

/** What the bar shows. */
export interface SubtitlesBarView {
  readonly canImport: boolean;
  /**
   * What a click on Import… does: it starts the import for the one video, or it opens the menu with
   * the videos. Null with no video.
   */
  readonly importFrom:
    | { readonly kind: "video"; readonly video: SubtitleVideo }
    | { readonly kind: "menu"; readonly videos: readonly SubtitleVideo[] }
    | null;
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
    canImport: !isRunning && videos.length > 0,
    importFrom:
      videos.length > 1
        ? { kind: "menu", videos }
        : videos.length === 1
          ? { kind: "video", video: videos[0] }
          : null,
    canExport: !isRunning && originalVideos.length > 0,
    originalVideos,
  };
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
