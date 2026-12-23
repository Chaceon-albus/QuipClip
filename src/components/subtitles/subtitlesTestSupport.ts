/** Lists for the tests of the subtitle window. No shipped module imports it. */

import type {
  SubtitleGroup,
  SubtitleList,
  SubtitleRow,
} from "@/features/speech/subtitlesWindow";
import type {
  SubtitlePress,
  SubtitlesWindowController,
} from "./subtitlesWindowController";

/** React permits 50 updates in the layout effects of one render. A fake page has the same limit. */
export const MAX_PASSES = 50;

/** A press of the left button of the mouse. */
export const LEFT_PRESS: SubtitlePress = { button: 0, ctrlKey: false, detail: 1 };

/** Makes a double click on the row, with the reports that the mouse gives. */
export function doubleClickRow(
  { press, doubleClick }: SubtitlesWindowController,
  row: number,
): void {
  press(row, LEFT_PRESS);
  press(row, { ...LEFT_PRESS, detail: 2 });
  doubleClick();
}

/** A row that starts at `startMs` and is one second long. */
export function testRow(startMs: number, text = `at ${startMs}`): SubtitleRow {
  return { startMs, endMs: startMs + 1000, label: "00:00:00.000", text };
}

/** `count` rows, one each two seconds. */
export function testRows(count: number, text?: string): SubtitleRow[] {
  return Array.from({ length: count }, (_, index) => testRow(index * 2000, text));
}

/**
 * The rows of the clip `clipId`, with the name of its video or with none, and with the number of its
 * subtitles.
 */
export function testGroup(
  clipId: string,
  rows: readonly SubtitleRow[],
  videoName: string | null = null,
  subtitles = 1,
): SubtitleGroup {
  return { clipId, subtitles, videoName, rows };
}

/** A complete list with `groups`. It names no video unless `options` says else. */
export function testList(
  groups: readonly SubtitleGroup[],
  options: Partial<Omit<SubtitleList, "groups">> = {},
): SubtitleList {
  return { revision: 1, truncated: false, videos: [], ...options, groups };
}
