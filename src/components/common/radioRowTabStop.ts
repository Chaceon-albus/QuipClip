/**
 * The Tab stop of a group of radio rows in a dialog, such as the list of the match prompt and
 * the list of the Autosaves dialog (ADR 089).
 *
 * A browser puts only the checked radio button of a group in the Tab order. The focus trap of a
 * Radix dialog does not know radio groups: when Tab goes past the last button and the focus loops,
 * the trap focuses the first element with a `tabIndex` of 0 or more, which can be a radio button
 * that is not checked. So only one radio button of the group has `tabIndex` 0: the checked one,
 * or the first one when none is checked. The others have -1. The arrow keys still move through
 * the whole group, because a radio button with `tabIndex` -1 can still take the focus.
 */

/** A row of a group of radio buttons. */
export interface RadioRow {
  readonly id: string;
  readonly selected: boolean;
}

/** The id of the row whose radio button is in the Tab order, or null for no row. */
export function radioRowTabStop(rows: readonly RadioRow[]): string | null {
  return (rows.find((row) => row.selected) ?? rows[0] ?? null)?.id ?? null;
}
