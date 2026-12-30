/**
 * The side of the main window of the subtitle window (ADR 091, "The messages"): it opens the
 * window with the list, sends a new list after a change, sends the row of the current subtitle, and
 * runs a jump of the window.
 *
 * The rules of the ADR that keep the order:
 *
 * - No update goes while an open runs. When the open answers, one update goes if the list changed
 *   in that time.
 * - Several changes in one task give one update, because the read of the facts waits for a
 *   microtask. `sendNow` does not wait. The answer to an edit needs a revision that no list from
 *   before the edit has (ADR 095). While an open runs, the first list from after the edit is the next
 *   one, so it goes after the open also when the subtitles changed back in that time.
 * - An update that finds no window ends the updates until the next open. The answer of an update
 *   from before a newer open is ignored.
 * - Each list has a higher revision than the list before it. Rust and the page of the window drop
 *   an older list that comes late, so an update does not wait for the one before it.
 * - The current row goes with the revision of the last list, after each open, after each new list
 *   and after each change of the row. The recognition that runs goes in the same message, also after
 *   each change of its progress (ADR 111). The rows of one list have one revision, so the order of
 *   these messages counts: one goes at a time, and after its answer only the newest state goes. A
 *   message that finds no window ends the updates, as an update does.
 * - A message that failed goes again after a timer (`createRetryTimer`), because the next change can stay
 *   away, and the window would show the progress of a recognition that ended until then (ADR 111). The
 *   timer does not wait when a change gives another list. A current row also goes again after each change
 *   that `subscribe` reports. A list does not, because it can be large, and a recognition gives many
 *   changes. It goes again with a new revision, so its current row goes again too. A current row that failed
 *   alone goes again with the revision that it had. The failure of a message from before a newer list or a
 *   newer open sends nothing again.
 * - A message with no answer in `ANSWER_WAIT_MS` failed.
 * - An open that failed with no word of Rust can have found or built the window. The updates go on then,
 *   until one of them finds no window. When the open worked after all, its late answer starts them again.
 *
 * While no window is open, a change of a store reads nothing and makes no list. The page gets no
 * message when the user closes the window, so the next message to the window finds that out.
 *
 * All effects are injected, so the tests need no store and no Tauri shell.
 */

import type { ClipTime } from "@/features/sequence/playback";
import type { CurrentCue } from "@/components/preview/subtitleTextStep";
import type {
  CurrentSubtitle,
  CurrentSubtitleMessage,
  OpenSubtitlesWindowResult,
  SubtitleJump,
  SubtitleList,
  SubtitlesRecognition,
  UpdateSubtitlesWindowResult,
} from "@/features/speech/subtitlesWindow";
import { createRetryTimer, withDeadline, type StartTimer } from "@/lib/timers";
import { cueStartOf } from "./subtitleCueStart";
import {
  sameSubtitleListFacts,
  subtitleGroupsOf,
  subtitleRowAt,
  subtitleRowOf,
  type SubtitleListFacts,
} from "./subtitlesWindowList";

/** What `createSubtitlesWindowSender` reads and calls. */
export interface SubtitlesWindowSenderDependencies {
  /** The facts that decide the list, now. */
  readonly readFacts: () => SubtitleListFacts;
  /** The current cue of the preview, now, or null when there is none. */
  readonly readCurrentCue: () => CurrentCue | null;
  /** The recognition that runs now, or null with none. */
  readonly readRecognition: () => SubtitlesRecognition | null;
  /**
   * Calls the listener after each change that can change the facts, the current cue or the recognition
   * that runs, and returns the function that stops it. The sender subscribes only while the window is
   * open, or while it opens.
   */
  readonly subscribe: (listener: () => void) => () => void;
  readonly open: (list: SubtitleList) => Promise<OpenSubtitlesWindowResult>;
  readonly update: (list: SubtitleList) => Promise<UpdateSubtitlesWindowResult>;
  readonly sendCurrent: (
    current: CurrentSubtitleMessage,
  ) => Promise<UpdateSubtitlesWindowResult>;
  /** The revision of the next list. It is higher than each one before it. */
  readonly nextRevision: () => number;
  /** Runs the callback after the current task of the page. `queueMicrotask` by default. */
  readonly schedule?: (callback: () => void) => void;
  /** Starts the timer of a message that failed, and of the wait for an answer. */
  readonly startTimer?: StartTimer;
  /** True while the page takes a jump: no dialog, no menu and no file dialog is open. */
  readonly canJump: () => boolean;
  /** Goes to a time of a clip. */
  readonly seek: (clipId: string, target: ClipTime) => void;
}

export interface SubtitlesWindowSender {
  /**
   * Opens the window with the list, or brings the open one forward with a new list. It does
   * nothing while an open runs: that open brings the window forward.
   */
  readonly open: () => Promise<void>;
  /**
   * Goes to the subtitle of a row of the last list. A jump from an older list does nothing,
   * because its row can be another subtitle now. This also holds after the update of the last list
   * failed, while the window can still show the list before it. A jump does nothing while the page
   * takes none (`canJump`).
   */
  readonly jump: (jump: SubtitleJump) => void;
  /**
   * Sends the list now when it changed after the last one. Gives a revision: that list and each later one
   * have the facts of now, or newer ones. While an open runs, a changed list goes at the end of the open.
   * When the sender knows of no open window, it sends nothing and gives 0. After the user closed the window,
   * it can give another number until the answer to a message says that no window is open.
   */
  readonly sendNow: () => number;
}

/**
 * The longest wait for the answer to a message, in milliseconds. The current rows go one at a time, so a lost
 * answer must not stop the later ones. Each message is safe to send again: Rust drops a list and a current
 * row that are not newer than the stored ones.
 */
export const ANSWER_WAIT_MS = 15_000;

const noAnswer = () =>
  ({
    kind: "failed",
    failure: { code: "unknown", detail: "The command gave no answer." },
  }) as const;

/** True when the two recognitions look the same in the subtitle window. */
function sameRecognition(
  a: SubtitlesRecognition | null,
  b: SubtitlesRecognition | null,
): boolean {
  return (
    a === b ||
    (a !== null &&
      b !== null &&
      a.name === b.name &&
      a.step === b.step &&
      a.percent === b.percent)
  );
}

/** Creates the sender of the lists and of the current rows of one page. */
export function createSubtitlesWindowSender({
  readFacts,
  readCurrentCue,
  readRecognition,
  subscribe,
  open,
  update,
  sendCurrent,
  nextRevision,
  schedule = queueMicrotask,
  startTimer,
  canJump,
  seek,
}: SubtitlesWindowSenderDependencies): SubtitlesWindowSender {
  let state: "closed" | "opening" | "open" = "closed";
  // The number of opens. An answer of a message from before the last open is old.
  let opens = 0;
  // The last list, with its facts, or null while no window is open.
  let last: { readonly facts: SubtitleListFacts; readonly list: SubtitleList } | null =
    null;
  // True when a list must go also with the facts of the last one: after the update of the last list
  // failed, and after `sendNow` gave a revision above that of the list of the open that runs.
  let mustSendList = false;
  let unsubscribe: (() => void) | null = null;
  let isScheduled = false;
  // The last current row that went, or null after it failed.
  let sentCurrent: CurrentSubtitle | null = null;
  // The number of the last message with a current row.
  let sequence = 0;
  // True while a current row has no answer.
  let isSendingCurrent = false;

  const makeList = (facts: SubtitleListFacts): SubtitleList => {
    const list = {
      revision: nextRevision(),
      ...subtitleGroupsOf(facts),
      videos: facts.videos,
    };
    last = { facts, list };
    mustSendList = false;
    return list;
  };

  const stop = (): void => {
    state = "closed";
    last = null;
    unsubscribe?.();
    unsubscribe = null;
    listRetry.reset();
    currentRetry.reset();
  };

  /**
   * Waits for the answer of a message to the open window. Calls `onEnd` with true when Rust has the
   * message, and with false when it failed. The answer does not count when no window is open any more, and
   * after a newer open.
   */
  const takeAnswer = async (
    answer: Promise<UpdateSubtitlesWindowResult>,
    onEnd: (arrived: boolean) => void,
  ): Promise<void> => {
    const opensAtSend = opens;
    const result = await withDeadline(answer, ANSWER_WAIT_MS, noAnswer, startTimer);
    if (opens !== opensAtSend || state !== "open") {
      return;
    }
    if (result.kind === "noWindow") {
      stop();
      return;
    }
    if (result.kind === "failed") {
      console.error("Failed to update the subtitle window:", result.failure);
    }
    onEnd(result.kind !== "failed");
  };

  const sendList = (facts: SubtitleListFacts): void => {
    const list = makeList(facts);
    void takeAnswer(update(list), (arrived) => {
      // The answer of an older list does not count, because the last list replaces it.
      if (last?.list !== list) {
        return;
      }
      if (arrived) {
        listRetry.reset();
      } else {
        mustSendList = true;
        listRetry.again();
      }
    });
  };

  /**
   * Sends the current row and the recognition that runs until the window has the newest state, or until
   * that state fails.
   */
  const sendCurrentRow = async (): Promise<void> => {
    if (isSendingCurrent) {
      return;
    }
    isSendingCurrent = true;
    // The last message of this loop. After its failure, the loop goes on only with another state.
    let sent: CurrentSubtitle | null = sentCurrent;
    while (state === "open" && last !== null) {
      const { facts, list } = last;
      const cue = readCurrentCue();
      const row = cue === null ? null : subtitleRowOf(facts, list.groups, cue);
      const recognition = readRecognition();
      if (
        sent?.revision === list.revision &&
        sent.row === row &&
        sameRecognition(sent.recognition, recognition)
      ) {
        break;
      }
      sent = { revision: list.revision, row, recognition };
      sentCurrent = sent;
      sequence += 1;
      await takeAnswer(sendCurrent({ ...sent, sequence }), (arrived) => {
        if (arrived) {
          currentRetry.reset();
        } else {
          sentCurrent = null;
          currentRetry.again();
        }
      });
    }
    isSendingCurrent = false;
  };

  /**
   * Sends one update when the list is not the last one, and the current row with the recognition that runs
   * when they are not the last ones, while the window is open. The last list goes again after its failure
   * only with `sendsFailedList`. A current row that failed always goes again.
   */
  const sendChange = (sendsFailedList: boolean): void => {
    // The end of a running open sends the change of that time.
    if (state !== "open") {
      return;
    }
    const facts = readFacts();
    if (
      last === null ||
      (mustSendList && sendsFailedList) ||
      !sameSubtitleListFacts(last.facts, facts)
    ) {
      sendList(facts);
    }
    void sendCurrentRow();
  };

  const noteChange = (): void => {
    if (isScheduled) {
      return;
    }
    isScheduled = true;
    schedule(() => {
      isScheduled = false;
      sendChange(false);
    });
  };

  /** Starts the updates of the window, which is open or can be open. */
  const goOn = (): void => {
    unsubscribe ??= subscribe(noteChange);
    state = "open";
    sendChange(true);
  };

  const listRetry = createRetryTimer(() => {
    sendChange(true);
  }, startTimer);
  const currentRetry = createRetryTimer(() => {
    sendChange(false);
  }, startTimer);

  return {
    open: async () => {
      if (state === "opening") {
        return;
      }
      const list = makeList(readFacts());
      state = "opening";
      opens += 1;
      listRetry.reset();
      currentRetry.reset();
      unsubscribe ??= subscribe(noteChange);
      const opensNow = opens;
      let isLate = false;
      const answer = open(list);
      void answer.then(({ kind }) => {
        if (isLate && kind === "opened" && opens === opensNow) {
          // An update can have found no window before this one was there, also when its answer is on its
          // way. That answer is old now.
          opens += 1;
          listRetry.reset();
          currentRetry.reset();
          mustSendList = true;
          goOn();
        }
      });
      const result = await withDeadline(answer, ANSWER_WAIT_MS, noAnswer, startTimer);
      isLate = true;
      if (result.kind === "failed") {
        console.error("Failed to open the subtitle window:", result.failure);
        const { code } = result.failure;
        if (code !== "unknown" && code !== "invalidResponse") {
          // Rust refused. It can have cleared the stored list, so no list and no jump counts any more.
          stop();
          return;
        }
        // The window can be open, and it can have no list. The next update finds out.
        mustSendList = true;
      }
      goOn();
    },
    jump: ({ revision, row }) => {
      if (last === null || last.list.revision !== revision || !canJump()) {
        return;
      }
      const target = subtitleRowAt(last.list.groups, row);
      const clip = last.facts.clips.find(({ clipId }) => clipId === target?.clipId);
      if (target !== null && clip !== undefined) {
        seek(clip.clipId, cueStartOf(target.row, clip.probe).target);
      }
    },
    sendNow: () => {
      sendChange(true);
      if (last === null) {
        return 0;
      }
      const { facts, list } = last;
      mustSendList ||=
        state === "opening" && !sameSubtitleListFacts(facts, readFacts());
      // The next list has at least the revision after the last one.
      return list.revision + (mustSendList ? 1 : 0);
    },
  };
}
