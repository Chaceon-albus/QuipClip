/**
 * The list of the subtitle window as the view draws it (ADR 091, "The list").
 *
 * The view draws items in one column: the name of a video, a subtitle, or the line at the end of a
 * list that is not complete. An item has a number, and a row, which is a subtitle, has a number of
 * its own. Both count from 0 through all groups. A jump sends the number of a row.
 *
 * A list can have 100,000 rows. The model keeps the rows of the message and adds only the first
 * numbers of each group, so it makes no object for a row.
 *
 * The clip, the number of its subtitles, the start and the end identify a cue, also in a later list
 * (ADR 095, "The same cue"). The search for a cue in another list uses the time order of the rows of a
 * group.
 *
 * Two clips of one video have the same subtitles, so a subtitle can have a row in each of them. When the
 * answer to an edit or to a deletion comes before the list that has the change, the page shows the change in
 * each of these rows until that list comes. `withSubtitleText` and `withoutSubtitle` make the model for that
 * time. It keeps the revision of the list. After `withoutSubtitle`, its row numbers are not those of that
 * list.
 *
 * The module is pure.
 */

import type {
  SubtitleCueName,
  SubtitleGroup,
  SubtitleList,
  SubtitleRow,
} from "@/features/speech/subtitlesWindow";

/** The rows of one clip, and their place in the list. */
export interface SubtitleListGroup extends SubtitleGroup {
  /** The number of the first row. */
  readonly firstRow: number;
  /** The number of the first item: the name when the group has one, or else the first row. */
  readonly firstItem: number;
}

/** A list with the numbers of its items and rows. */
export interface SubtitleListModel {
  readonly revision: number;
  readonly groups: readonly SubtitleListGroup[];
  readonly rowCount: number;
  readonly itemCount: number;
  /** True when the last item is the line that says that the list is not complete. */
  readonly truncated: boolean;
  /** The length of the longest time label, in characters. All rows give the time this width. */
  readonly labelLength: number;
}

/** What an item is. */
export type SubtitleListItem =
  | { readonly kind: "name"; readonly group: SubtitleListGroup }
  | { readonly kind: "row"; readonly group: SubtitleListGroup; readonly row: number }
  | { readonly kind: "end" };

/** The keys that move the selection. */
export type SubtitleSelectionMove = "previous" | "next" | "first" | "last";

/** The first and the last number of a range, both included. */
export interface NumberRange {
  readonly first: number;
  readonly last: number;
}

/** The model before the first list. */
export const EMPTY_SUBTITLE_LIST_MODEL: SubtitleListModel = {
  revision: 0,
  groups: [],
  rowCount: 0,
  itemCount: 0,
  truncated: false,
  labelLength: 0,
};

/** Numbers the items and the rows of `list`. */
export function createSubtitleListModel(
  list: Pick<SubtitleList, "revision" | "groups" | "truncated">,
): SubtitleListModel {
  const groups: SubtitleListGroup[] = [];
  let rowCount = 0;
  let itemCount = 0;
  let labelLength = 0;
  for (const { clipId, subtitles, videoName, rows } of list.groups) {
    groups.push({
      clipId,
      subtitles,
      videoName,
      rows,
      firstRow: rowCount,
      firstItem: itemCount,
    });
    rowCount += rows.length;
    itemCount += rows.length + (videoName === null ? 0 : 1);
    for (const { label } of rows) {
      labelLength = Math.max(labelLength, label.length);
    }
  }
  const truncated = list.truncated && rowCount > 0;
  return {
    revision: list.revision,
    groups,
    rowCount,
    itemCount: itemCount + (truncated ? 1 : 0),
    truncated,
    labelLength,
  };
}

/**
 * The last index of `count` ascending values that is not more than `target`, or -1 when each value
 * is more than it.
 */
export function lastIndexAtMost(
  count: number,
  valueAt: (index: number) => number,
  target: number,
): number {
  let low = 0;
  let high = count;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (valueAt(middle) <= target) {
      low = middle + 1;
    } else {
      high = middle;
    }
  }
  return low - 1;
}

/** The group that holds the row `row`. */
function groupOfRow(model: SubtitleListModel, row: number): SubtitleListGroup {
  const { groups } = model;
  return groups[lastIndexAtMost(groups.length, (i) => groups[i].firstRow, row)];
}

/** The number of the item of the first row of `group`. */
function firstRowItem(group: SubtitleListGroup): number {
  return group.firstItem + (group.videoName === null ? 0 : 1);
}

/** The subtitle of the row `row`. */
export function subtitleOfRow(model: SubtitleListModel, row: number): SubtitleRow {
  const group = groupOfRow(model, row);
  return group.rows[row - group.firstRow];
}

/** The number of the item of the row `row`. */
export function itemOfRow(model: SubtitleListModel, row: number): number {
  const group = groupOfRow(model, row);
  return firstRowItem(group) + (row - group.firstRow);
}

/** What the item `item` is. */
export function subtitleListItemAt(
  model: SubtitleListModel,
  item: number,
): SubtitleListItem {
  if (model.truncated && item === model.itemCount - 1) {
    return { kind: "end" };
  }
  const { groups } = model;
  const group =
    groups[lastIndexAtMost(groups.length, (i) => groups[i].firstItem, item)];
  const place = item - firstRowItem(group);
  return place < 0
    ? { kind: "name", group }
    : { kind: "row", group, row: group.firstRow + place };
}

/** The first row at or after the item `item`, or the last row when no row follows. */
export function rowAtOrAfterItem(model: SubtitleListModel, item: number): number {
  const found = subtitleListItemAt(model, item);
  switch (found.kind) {
    case "row":
      return found.row;
    case "name":
      return found.group.firstRow;
    case "end":
      return model.rowCount - 1;
  }
}

/** The last row at or before the item `item`, or the first row when no row comes before it. */
export function rowAtOrBeforeItem(model: SubtitleListModel, item: number): number {
  const found = subtitleListItemAt(model, item);
  switch (found.kind) {
    case "row":
      return found.row;
    case "name":
      return Math.max(0, found.group.firstRow - 1);
    case "end":
      return model.rowCount - 1;
  }
}

/**
 * The items to show with the row `row`: the row, the name of the video when the row is the first
 * one of its group, and the line at the end when the row is the last one of the list. So Home shows
 * the first name, and End shows that line.
 */
export function itemsToShowWithRow(model: SubtitleListModel, row: number): NumberRange {
  const group = groupOfRow(model, row);
  const item = itemOfRow(model, row);
  return {
    first: row === group.firstRow ? group.firstItem : item,
    last: row === model.rowCount - 1 ? model.itemCount - 1 : item,
  };
}

/** The group of the clip `clipId`, or null. */
function groupOfClip(
  model: SubtitleListModel,
  clipId: string,
): SubtitleListGroup | null {
  return model.groups.find((group) => group.clipId === clipId) ?? null;
}

/** The name of the cue of the row `row`. It names the same cue in each later list. */
export function cueNameOfRow(model: SubtitleListModel, row: number): SubtitleCueName {
  const { clipId, subtitles } = groupOfRow(model, row);
  const { startMs, endMs } = subtitleOfRow(model, row);
  return { clipId, subtitles, startMs, endMs };
}

/**
 * True when the two names name one subtitle of one recognition or of one import. The clips can differ,
 * because two clips of one video have the same subtitles.
 */
export function isSameSubtitle(a: SubtitleCueName, b: SubtitleCueName): boolean {
  return a.subtitles === b.subtitles && a.startMs === b.startMs && a.endMs === b.endMs;
}

/** The number of the row of the subtitle in the rows of `group`, from 0, or null. */
function indexInGroup(
  { subtitles, rows }: SubtitleGroup,
  { subtitles: wanted, startMs, endMs }: SubtitleCueName,
): number | null {
  if (subtitles !== wanted) {
    return null;
  }
  const index = lastIndexAtMost(rows.length, (i) => rows[i].startMs, startMs);
  return index >= 0 && rows[index].startMs === startMs && rows[index].endMs === endMs
    ? index
    : null;
}

/** The row of the cue `cue` in its clip, or null when `model` does not have it. */
export function rowOfCue(
  model: SubtitleListModel,
  cue: SubtitleCueName,
): number | null {
  const group = groupOfClip(model, cue.clipId);
  const index = group === null ? null : indexInGroup(group, cue);
  return group === null || index === null ? null : group.firstRow + index;
}

/** The rows of the subtitle `cue` in all clips that have it, in their order. */
export function rowsOfSubtitle(
  model: SubtitleListModel,
  cue: SubtitleCueName,
): number[] {
  return model.groups.flatMap((group) => {
    const index = indexInGroup(group, cue);
    return index === null ? [] : [group.firstRow + index];
  });
}

/**
 * The row of `model` that has the cue of the row `row` of `before`. Null when `model` does not have
 * that cue.
 */
export function findSameSubtitle(
  model: SubtitleListModel,
  before: SubtitleListModel,
  row: number,
): number | null {
  return rowOfCue(model, cueNameOfRow(before, row));
}

/**
 * The first row from `row` on for which `stays` is true, or else the nearest one before `row`. Null when
 * there is none. It gives the row that has the selection after a deletion.
 */
export function rowThatStays(
  { rowCount }: Pick<SubtitleListModel, "rowCount">,
  row: number,
  stays: (row: number) => boolean,
): number | null {
  for (let next = row; next < rowCount; next += 1) {
    if (stays(next)) {
      return next;
    }
  }
  for (let next = row - 1; next >= 0; next -= 1) {
    if (stays(next)) {
      return next;
    }
  }
  return null;
}

/** `model` with other rows in each clip that has the subtitle `cue`. A group with no row goes away. */
function withOtherRows(
  model: SubtitleListModel,
  cue: SubtitleCueName,
  change: (rows: readonly SubtitleRow[], index: number) => readonly SubtitleRow[],
): SubtitleListModel {
  const { revision, truncated, groups } = model;
  return createSubtitleListModel({
    revision,
    truncated,
    groups: groups
      .map((group) => {
        const index = indexInGroup(group, cue);
        return index === null ? group : { ...group, rows: change(group.rows, index) };
      })
      .filter((group) => group.rows.length > 0),
  });
}

/** `model` with the text `text` in each row of the subtitle `cue`. */
export function withSubtitleText(
  model: SubtitleListModel,
  cue: SubtitleCueName,
  text: string,
): SubtitleListModel {
  return withOtherRows(model, cue, (rows, index) =>
    rows.map((row, other) => (other === index ? { ...row, text } : row)),
  );
}

/** `model` without the rows of the subtitle `cue`. */
export function withoutSubtitle(
  model: SubtitleListModel,
  cue: SubtitleCueName,
): SubtitleListModel {
  return withOtherRows(model, cue, (rows, index) =>
    rows.filter((_, other) => other !== index),
  );
}

/**
 * The row of `model` nearest to the place of the row `row` of `before`, for the scroll position
 * when `model` does not have that cue. Null when `model` has no row.
 *
 * - `model` has the clip: the row of the clip whose start is nearest to the start of the cue.
 * - The clip is gone: the first row of the next clip that `model` still has, or else the last row of
 *   the clip before it that `model` still has, or else the first row of the list.
 */
export function findNearSubtitle(
  model: SubtitleListModel,
  before: SubtitleListModel,
  row: number,
): number | null {
  if (model.rowCount === 0) {
    return null;
  }
  const old = groupOfRow(before, row);
  const group = groupOfClip(model, old.clipId);
  if (group !== null) {
    const { startMs } = subtitleOfRow(before, row);
    const { rows } = group;
    const index = lastIndexAtMost(rows.length, (i) => rows[i].startMs, startMs);
    const followingIsNearer =
      index < 0 ||
      (index + 1 < rows.length &&
        rows[index + 1].startMs - startMs < startMs - rows[index].startMs);
    return group.firstRow + (followingIsNearer ? index + 1 : index);
  }
  const place = before.groups.indexOf(old);
  // One map, because the loops can look for each clip of a list with many clips.
  const groups = new Map(model.groups.map((found) => [found.clipId, found]));
  for (const { clipId } of before.groups.slice(place + 1)) {
    const next = groups.get(clipId);
    if (next !== undefined) {
      return next.firstRow;
    }
  }
  for (const { clipId } of before.groups.slice(0, place).reverse()) {
    const previous = groups.get(clipId);
    if (previous !== undefined) {
      return previous.firstRow + previous.rows.length - 1;
    }
  }
  return 0;
}

/**
 * The row that a key selects, or null for a list with no row.
 *
 * With no selection, the next row is the first row in view, and the previous row is the last row in
 * view. A user who scrolled to a place therefore does not lose it.
 */
export function moveSubtitleSelection(
  model: SubtitleListModel,
  selected: number | null,
  move: SubtitleSelectionMove,
  inView: NumberRange | null,
): number | null {
  if (model.rowCount === 0) {
    return null;
  }
  const last = model.rowCount - 1;
  switch (move) {
    case "first":
      return 0;
    case "last":
      return last;
    case "next":
      return selected === null ? (inView?.first ?? 0) : Math.min(last, selected + 1);
    case "previous":
      return selected === null ? (inView?.last ?? last) : Math.max(0, selected - 1);
  }
}
