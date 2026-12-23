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
 *   and after each change of the row. The rows of one list have one revision, so the order of these
 *   messages counts: one goes at a time, and after its answer only the newest state goes. A message
 *   that finds no window ends the updates, as an update does.
 * - An update or a current row that failed goes again after the next change that `subscribe`
 *   reports, also when that change gives the same list and the same row. A list goes again with a
 *   new revision, so its current row goes again too. A current row that failed alone goes again
 *   with the revision that it had. No timer sends a message again. The failure of a message from
 *   before a newer list or a newer open sends nothing again.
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
  OpenSubtitlesWindowResult,
  SubtitleJump,
  SubtitleList,
  UpdateSubtitlesWindowResult,
} from "@/features/speech/subtitlesWindow";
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
  /**
   * Calls the listener after each change that can change the facts or the current cue, and returns
   * the function that stops it. The sender subscribes only while the window is open, or while it
   * opens.
   */
  readonly subscribe: (listener: () => void) => () => void;
  readonly open: (list: SubtitleList) => Promise<OpenSubtitlesWindowResult>;
  readonly update: (list: SubtitleList) => Promise<UpdateSubtitlesWindowResult>;
  readonly sendCurrent: (
    current: CurrentSubtitle,
  ) => Promise<UpdateSubtitlesWindowResult>;
  /** The revision of the next list. It is higher than each one before it. */
  readonly nextRevision: () => number;
  /** Runs the callback after the current task of the page. `queueMicrotask` by default. */
  readonly schedule?: (callback: () => void) => void;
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
   * When the sender knows of no open window, it sends nothing and gives 0. It learns of the close of the window
   * from the answer to its next message, so until then it gives a revision whose list no window takes.
   */
  readonly sendNow: () => number;
}

/** Creates the sender of the lists and of the current rows of one page. */
export function createSubtitlesWindowSender({
  readFacts,
  readCurrentCue,
  subscribe,
  open,
  update,
  sendCurrent,
  nextRevision,
  schedule = queueMicrotask,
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
  };

  /** Waits for the answer of a message to the open window. Calls `onFailure` when it failed. */
  const takeAnswer = async (
    answer: Promise<UpdateSubtitlesWindowResult>,
    onFailure: () => void,
  ): Promise<void> => {
    const opensAtSend = opens;
    const result = await answer;
    if (opens !== opensAtSend || state !== "open") {
      return;
    }
    if (result.kind === "noWindow") {
      stop();
    } else if (result.kind === "failed") {
      console.error("Failed to update the subtitle window:", result.failure);
      onFailure();
    }
  };

  const sendList = (facts: SubtitleListFacts): void => {
    const list = makeList(facts);
    void takeAnswer(update(list), () => {
      // The failure of an older list does not count, because the last list replaces it.
      mustSendList ||= last?.list === list;
    });
  };

  /** Sends the current row until the window has the newest state, or until that state fails. */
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
      if (sent?.revision === list.revision && sent.row === row) {
        break;
      }
      sent = { revision: list.revision, row };
      sentCurrent = sent;
      await takeAnswer(sendCurrent(sent), () => {
        sentCurrent = null;
      });
    }
    isSendingCurrent = false;
  };

  /**
   * Sends one update when the list is not the last one, and the current row when it is not the last
   * one, while the window is open. A message that failed goes again.
   */
  const sendChange = (): void => {
    // The end of a running open sends the change of that time.
    if (state !== "open") {
      return;
    }
    const facts = readFacts();
    if (last === null || mustSendList || !sameSubtitleListFacts(last.facts, facts)) {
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
      sendChange();
    });
  };

  return {
    open: async () => {
      if (state === "opening") {
        return;
      }
      const list = makeList(readFacts());
      state = "opening";
      opens += 1;
      unsubscribe ??= subscribe(noteChange);
      const result = await open(list);
      if (result.kind === "failed") {
        // Rust can have cleared the stored list, so no list and no jump counts any more.
        stop();
        console.error("Failed to open the subtitle window:", result.failure);
        return;
      }
      state = "open";
      sendChange();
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
      sendChange();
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
