/**
 * The rules by which the list follows the current subtitle (ADR 091, "The list follows the current
 * subtitle").
 *
 * One mode holds the state:
 *
 * - `follows`: the list follows the current subtitle, and no scroll is due.
 * - `due`: the list follows, and the current subtitle changed. The list must scroll to the row,
 *   unless the row is completely in view. This waits, or it runs at once when nothing holds it.
 * - `away`: the user went to another place, so the list does not follow. The button Go to Current
 *   Time is enabled only in this mode.
 *
 * `scrollWhenFree` is the one place where the list scrolls by itself. It does nothing while the
 * list is not measured, because the row can be at another place than the estimated heights say. It
 * does not scroll while the menu of a row is open, while the field of a row is open (ADR 095), while
 * the user scrolls, and for `POINTER_WAIT_MS` after the last move or press of the pointer. The end of
 * each of these calls it again, and it acts on the row that is current then.
 *
 * The module has no React and no DOM. It does not know the row: `rowView` and `scrollToRow` act on
 * the row that is current at the time of the call.
 */

import type { RowView, ScheduleTimer } from "./subtitleListViewport";

/** The time without a move of the pointer after which the list can scroll, in milliseconds. */
export const POINTER_WAIT_MS = 1000;

/** What the following reads and calls. */
export interface SubtitleFollowDependencies {
  /**
   * How much of the current row is in view, or null with no current subtitle. When the look finds a
   * scroll of the user, the scroll is reported (`userMoved`) before the answer.
   */
  readonly rowView: () => RowView | null;
  /** False while `rowView` can be wrong, because it counts with estimated heights. */
  readonly isMeasured: () => boolean;
  /** Scrolls to the current row. */
  readonly scrollToRow: () => void;
  /** True while the menu or the field of a row is open, and while the user scrolls. */
  readonly isHeld: () => boolean;
  /** Receives each change of the answer to "does the list follow?". It is true at the start. */
  readonly onChange: (follows: boolean) => void;
  readonly schedule: ScheduleTimer;
}

export interface SubtitleFollow {
  /** Reports that another row is current, or that none is. */
  readonly currentChanged: () => void;
  /** Reports a scroll of the user, or a key that moved the selection. A due scroll goes away. */
  readonly userMoved: () => void;
  /**
   * Looks at the row again: at the end of a scroll of the user, and during it when the list is
   * measured again. A due scroll stays due.
   */
  readonly lookAgain: () => void;
  /**
   * Reports that the list is measured after it scrolled to show the field of a row (ADR 095). Such a
   * scroll can bring the current row into view, and the list then follows again. It never ends the
   * following.
   */
  readonly fieldShown: () => void;
  /** Reports a move or a press of the pointer in the list. */
  readonly pointerMoved: () => void;
  /** Reports that the menu or the field of a row closed. */
  readonly rowReleased: () => void;
  /** Reports that the list is measured again, and that the user does not scroll. */
  readonly measured: () => void;
  /** Goes to the current row at once, and follows from there: the button. */
  readonly show: () => void;
}

/** Creates the following of a new window, which follows from its start. */
export function createSubtitleFollow({
  rowView,
  isMeasured,
  scrollToRow,
  isHeld,
  onChange,
  schedule,
}: SubtitleFollowDependencies): SubtitleFollow {
  let mode: "follows" | "due" | "away" = "follows";
  /** Stops the timer that runs after a move of the pointer, or null. */
  let stopWaiting: (() => void) | null = null;

  const setMode = (next: typeof mode): void => {
    const followed = mode !== "away";
    mode = next;
    if ((mode !== "away") !== followed) {
      onChange(!followed);
    }
  };

  const scrollWhenFree = (): void => {
    // The look at the row comes first. It can find a scroll of the user whose event did not come
    // yet, and `userMoved` then runs during the look.
    const view = rowView();
    if (mode !== "due" || !isMeasured()) {
      return;
    }
    if (view !== null && view !== "all") {
      if (stopWaiting !== null || isHeld()) {
        return;
      }
      scrollToRow();
    }
    setMode("follows");
  };

  /**
   * This look does not wait for the measured heights. In a scroll, the list looks again when it is
   * measured (`lookAgain`). After a key, no second look comes, so an estimate can decide.
   */
  const userMoved = (): void => {
    const view = rowView();
    setMode(view === "all" || view === "part" ? "follows" : "away");
  };

  return {
    currentChanged: () => {
      if (mode !== "away") {
        setMode("due");
      } else if (rowView() === "all" && isMeasured()) {
        // An estimate is not enough here: the next subtitle would then scroll the list away from
        // the place that the user reads.
        setMode("follows");
      }
      scrollWhenFree();
    },
    userMoved,
    lookAgain: () => {
      // The look at a movement can use estimated heights. The last movement can come with no scroll
      // event, and the row of a key shows again at the end. A scroll that became due during the
      // scroll of the user stays due.
      if (mode !== "due") {
        userMoved();
      }
      scrollWhenFree();
    },
    fieldShown: () => {
      if (mode === "away") {
        userMoved();
      }
    },
    pointerMoved: () => {
      stopWaiting?.();
      stopWaiting = schedule(() => {
        stopWaiting = null;
        scrollWhenFree();
      }, POINTER_WAIT_MS);
    },
    rowReleased: scrollWhenFree,
    measured: scrollWhenFree,
    show: () => {
      // The scroll can also find such a scroll of the user, and the click comes after it.
      scrollToRow();
      setMode("follows");
    },
  };
}
