/**
 * The side of the main window of the subtitle window (ADR 091, "The messages"): it opens the
 * window with the list, sends a new list after a change, and runs a jump of the window.
 *
 * The rules of the ADR that keep the order:
 *
 * - No update goes while an open runs. When the open answers, one update goes if the list changed
 *   in that time.
 * - Several changes in one task give one update, because the read of the facts waits for a
 *   microtask.
 * - An update that finds no window ends the updates until the next open. The answer of an update
 *   from before a newer open is ignored.
 * - Each list has a higher revision than the list before it. Rust and the page of the window drop
 *   an older list that comes late, so an update does not wait for the one before it.
 *
 * While no window is open, a change of a store reads nothing and makes no list. The page gets no
 * message when the user closes the window, so the next update finds that out.
 *
 * All effects are injected, so the tests need no store and no Tauri shell.
 */

import type { ClipTime } from "@/features/sequence/playback";
import type {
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
  type SubtitleListFacts,
} from "./subtitlesWindowList";

/** What `createSubtitlesWindowSender` reads and calls. */
export interface SubtitlesWindowSenderDependencies {
  /** The facts that decide the list, now. */
  readonly readFacts: () => SubtitleListFacts;
  /**
   * Calls the listener after each change that can change the facts, and returns the function that
   * stops it. The sender subscribes only while the window is open, or while it opens.
   */
  readonly subscribe: (listener: () => void) => () => void;
  readonly open: (list: SubtitleList) => Promise<OpenSubtitlesWindowResult>;
  readonly update: (list: SubtitleList) => Promise<UpdateSubtitlesWindowResult>;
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
   * because its row can be another subtitle now. So does a jump while the page takes none
   * (`canJump`).
   */
  readonly jump: (jump: SubtitleJump) => void;
}

/** Creates the sender of the lists of one page. */
export function createSubtitlesWindowSender({
  readFacts,
  subscribe,
  open,
  update,
  nextRevision,
  schedule = queueMicrotask,
  canJump,
  seek,
}: SubtitlesWindowSenderDependencies): SubtitlesWindowSender {
  let state: "closed" | "opening" | "open" = "closed";
  // The number of opens. An answer of an update from before the last open is old.
  let opens = 0;
  // The last list, with its facts, or null while no window is open.
  let last: { readonly facts: SubtitleListFacts; readonly list: SubtitleList } | null =
    null;
  let unsubscribe: (() => void) | null = null;
  let isScheduled = false;

  const makeList = (facts: SubtitleListFacts): SubtitleList => {
    const list = { revision: nextRevision(), ...subtitleGroupsOf(facts) };
    last = { facts, list };
    return list;
  };

  const stop = (): void => {
    state = "closed";
    last = null;
    unsubscribe?.();
    unsubscribe = null;
  };

  /** Sends one update when the window is open and the list is not the last one. */
  const sendChange = async (): Promise<void> => {
    // The end of a running open sends the change of that time.
    if (state !== "open") {
      return;
    }
    const facts = readFacts();
    if (last !== null && sameSubtitleListFacts(last.facts, facts)) {
      return;
    }
    const opensAtSend = opens;
    const result = await update(makeList(facts));
    if (opens !== opensAtSend || state !== "open") {
      return;
    }
    if (result.kind === "noWindow") {
      stop();
    } else if (result.kind === "failed") {
      console.error("Failed to update the subtitle window:", result.failure);
    }
  };

  const noteChange = (): void => {
    if (isScheduled) {
      return;
    }
    isScheduled = true;
    schedule(() => {
      isScheduled = false;
      void sendChange();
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
      await sendChange();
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
  };
}
