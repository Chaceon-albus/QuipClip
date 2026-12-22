/**
 * The labels that tell the videos of the timeline apart (ADR 091): the list of the Save Subtitles
 * dialog shows them, and the headings of the subtitle window use the same ones.
 *
 * The label of a video is the name of its file. Two videos can have one name: files in different
 * folders, or two imports of a file that grew (ADR 058). Then the label also has the name of the
 * folder of the file. When another video has the same name and the same name of the folder, the
 * label also has the number of the first clip of the video on the timeline, which no other video
 * has.
 *
 * The labels depend on the clips and the files only, not on the results. So a video keeps its label
 * when another video gets a result, and each place that shows the label shows the same one.
 *
 * The module has no React, DOM or store dependency.
 */

import type { ImportMediaResult } from "@/features/media/types";
import { splitFilePath, stripVerbatimPrefix } from "@/lib/fileName";
import type { Clip } from "@/types/project";

/** The label of a video. `videoLabelText` gives its text. */
export interface VideoLabel {
  /** The name of the file. */
  readonly name: string;
  /** What tells the video apart from another video with the same name, or null for a unique name. */
  readonly detail: {
    /** The name of the folder of the file, or the root for a file in the root, such as `C:\`. */
    readonly folder: string;
    /**
     * The number of the first clip of the video on the timeline, from 1, or null when no other
     * video has the same name and the same name of the folder.
     */
    readonly clipNumber: number | null;
  } | null;
}

/** The facts of the stores that decide the labels. */
export interface VideoLabelFacts {
  /** The clips of the timeline, in their order. */
  readonly clips: readonly Pick<Clip, "sourceId">[];
  /** The imported media of the sources, by source ID. */
  readonly sources: Readonly<
    Record<string, Pick<ImportMediaResult, "path" | "fileName">>
  >;
}

/**
 * The key of a name in the test for equal names. One name can have two forms in Unicode, such as
 * が as one character or as か and a mark. They look the same, so they count as equal.
 */
const nameKey = (...names: string[]) => JSON.stringify(names).normalize("NFC");

/** The number of times that each key of `keys` occurs. */
function countOf(keys: readonly string[]): ReadonlyMap<string, number> {
  const counts = new Map<string, number>();
  for (const key of keys) {
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  return counts;
}

/**
 * The label of each video on the timeline, by source ID. A clip whose source has no imported media
 * gives no label, and it still counts for the numbers of the clips.
 */
export function videoLabelsOf({
  clips,
  sources,
}: VideoLabelFacts): ReadonlyMap<string, VideoLabel> {
  const videos = new Map<
    string,
    { readonly name: string; readonly folder: string; readonly clipNumber: number }
  >();
  for (const [index, { sourceId }] of clips.entries()) {
    const media = sources[sourceId];
    if (media === undefined || videos.has(sourceId)) {
      continue;
    }
    const path = stripVerbatimPrefix(media.path);
    videos.set(sourceId, {
      name: media.fileName,
      // The path of an imported file is absolute, so it always names a folder.
      folder: splitFilePath(path)?.folderName ?? path,
      clipNumber: index + 1,
    });
  }
  const all = [...videos.values()];
  const names = countOf(all.map(({ name }) => nameKey(name)));
  const places = countOf(all.map(({ name, folder }) => nameKey(name, folder)));
  const isShared = (counts: ReadonlyMap<string, number>, key: string) =>
    (counts.get(key) ?? 0) > 1;
  return new Map(
    [...videos].map(([sourceId, { name, folder, clipNumber }]) => [
      sourceId,
      {
        name,
        detail: isShared(names, nameKey(name))
          ? {
              folder,
              clipNumber: isShared(places, nameKey(name, folder)) ? clipNumber : null,
            }
          : null,
      },
    ]),
  );
}

/** The catalog keys of the two texts of a label with a detail. Each text starts with the name. */
export const VIDEO_LABEL_KEYS = {
  folder: "videoLabel.folder",
  clip: "videoLabel.clip",
} as const;

/**
 * The text of `label` in the language of `translate`. It starts with `label.name`, so a control
 * that has one line can shorten the name and the rest of the text apart.
 */
export function videoLabelText(
  { name, detail }: VideoLabel,
  translate: (key: string, values: Readonly<Record<string, string | number>>) => string,
): string {
  if (detail === null) {
    return name;
  }
  const { folder, clipNumber } = detail;
  return clipNumber === null
    ? translate(VIDEO_LABEL_KEYS.folder, { name, folder })
    : translate(VIDEO_LABEL_KEYS.clip, { name, folder, number: clipNumber });
}
