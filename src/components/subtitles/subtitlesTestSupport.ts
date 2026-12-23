/** Lists for the tests of the subtitle window. No shipped module imports it. */

import type {
  SubtitleGroup,
  SubtitleList,
  SubtitleRow,
} from "@/features/speech/subtitlesWindow";

/** A row that starts at `startMs` and is one second long. */
export function testRow(startMs: number, text = `at ${startMs}`): SubtitleRow {
  return { startMs, endMs: startMs + 1000, label: "00:00:00.000", text };
}

/** `count` rows, one each two seconds. */
export function testRows(count: number, text?: string): SubtitleRow[] {
  return Array.from({ length: count }, (_, index) => testRow(index * 2000, text));
}

/** The rows of the clip `clipId`, with the name of its video or with none. */
export function testGroup(
  clipId: string,
  rows: readonly SubtitleRow[],
  videoName: string | null = null,
): SubtitleGroup {
  return { clipId, videoName, rows };
}

/** A complete list with `groups`. It names no video unless `options` says else. */
export function testList(
  groups: readonly SubtitleGroup[],
  options: Partial<Omit<SubtitleList, "groups">> = {},
): SubtitleList {
  return { revision: 1, truncated: false, videos: [], ...options, groups };
}
