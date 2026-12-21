/**
 * The match prompt (ADR 089, "The match at an import").
 *
 * A request of videos (the Open action and a drop) can match when the sequence had no clip at the
 * start of its turn in the line of the imports. At the end of the import, the match holds when
 * the sequence has only the clips that the request added, in the order of the import, with no
 * segment and no audio override. As in the content of the project (`projectContentOf`), only the
 * segments that are live and the overrides of the sources that the clips name count: the store
 * keeps the override of a source that no clip uses, for Undo. The prompt then keeps the content
 * of the project and the
 * identifiers of those clips, and it sends `match_source_autosaves` outside the line with the
 * facts that `import_media` answered at this import. It leaves out the entry of the project, each
 * discarded entry, and each entry with no segment. When entries are left, the prompt shows them.
 *
 * The match holds only while the content of the project and the identifiers of the clips are the
 * ones that the prompt kept. When one changes, the prompt drops the answer and closes. Continue
 * gives the test of the match to the open or the restore that it starts, which tests again when
 * its turn starts and in its step 2.
 *
 * # When it shows
 *
 * The prompt shows only while no other dialog of the window is open, no flow of the quit guard
 * runs, the quit did not start, and no trim of a segment edge is armed, drags or waits to commit:
 * the gate of the recovery prompt of ADR 073. Otherwise it waits, and it shows when each of them
 * ended. It needs no polling: only while an answer waits and the prompt cannot show, it subscribes
 * to each source that can end the wait (`watch`): the quit guard (`subscribe`), the project
 * dialog, the dialog of a save that failed, the export dialog, the Autosaves dialog, the Recognize
 * Speech dialog, Save Subtitles, an open step of the export that waits, the trim session, the file
 * dialogs of the system, the native context menus, and the document for each other modal layer
 * (`MODAL_LAYER_SELECTOR`, with a `MutationObserver` on the body). Each notification queues one
 * test in a microtask, so a test never sees a store in the middle of a change, such as the moment
 * between the end of a flow and the start of the next one.
 *
 * Three hand-offs would otherwise leave a moment in which the prompt could show and take the place
 * of what the user asked for:
 *
 * - An Export request whose open step still checks the source counts as the export dialog
 *   (`isExportOpenStepWaiting`).
 * - The Open dialog counts as a file dialog of the system until the quit guard took its request
 *   (`openMediaFileDialog`), so the gate sees the dialog or the flow of the guard.
 * - A native context menu counts as open while its choice is pending after the popup reply
 *   (`isChoicePending`), so the item that the user chose runs first.
 *
 * # The buttons
 *
 * - Continue: the prompt closes, and the open of the project file or the restore of the selected
 *   entry starts through the quit guard (`matchContinueAction`). When the open or the restore
 *   started, the prompt does not show again for that match. When the guard refused the request,
 *   or the open step stopped at once with `blocked` and changed nothing, the match stays, and the
 *   prompt shows again when it can, with the same entry selected.
 * - Not Now, Escape and each other dismissal: the prompt closes, and each entry stays. A later
 *   request that matches can show the prompt again.
 *
 * A request to quit while the prompt shows runs the quit above it, with no other change.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import { exportPanelStore } from "@/features/export/panelStore";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import type { ImportMediaResult } from "@/features/media/types";
import { projectContentOf, type ProjectContent } from "@/features/project/document";
import type {
  OpenProjectOptions,
  RestoreEntry,
  RestoreProjectOptions,
} from "@/features/project/openStep";
import { projectSaveErrorStore } from "@/features/project/saveErrorStore";
import type { AutosaveController } from "@/features/recovery/autosaveController";
import {
  filterMatchEntries,
  matchContinueAction,
} from "@/features/recovery/autosaveDecisions";
import type {
  AutosaveMatchedEntry,
  AutosaveMatchResult,
  AutosaveMatchSource,
} from "@/features/recovery/autosaveTypes";
import { normalizeAutosaveCommandError } from "@/features/recovery/autosaveValidation";
import {
  isRecognizeSpeechDialogOpen,
  recognizeSpeechDialogStore,
} from "@/components/speech/recognizeSpeechDialogController";
import {
  isSubtitleSaveActive,
  subtitleSaveStore,
} from "@/components/speech/subtitleSaveController";
import { autosaveController } from "@/features/recovery/pageController";
import type { ImportClipsReport } from "@/features/sequence/importClips";
import { liveSegments, timelineStore } from "@/features/timeline/store";
import { subscribeSystemFileDialog } from "@/lib/systemFileDialog";
import {
  autosavesDialogStore,
  isAutosavesDialogOpen,
} from "./autosavesDialogController";
import {
  isExportOpenStepWaiting,
  subscribeExportOpenStep,
} from "./exportFlowController";
import { nativeContextMenuState } from "./nativeContextMenuState";
import { isOtherDialogOpen } from "./projectOpenStep";
import { quitGuard } from "./quitGuardController";

/** What the prompt shows. */
export interface MatchPromptState {
  /** The entries that the prompt shows, the newest first, or null while the prompt is closed. */
  readonly entries: readonly AutosaveMatchedEntry[] | null;
  /** The `<id>` of the selected entry, or null while the prompt is closed. */
  readonly selected: string | null;
}

/** The part of the answer of an open or of a restore that the prompt reads. */
export interface MatchContinueResult {
  readonly status: string;
}

/** A source of notifications: it calls the listener, and answers the function that stops it. */
export type MatchPromptSource = (listener: () => void) => () => void;

/** The stores of the session that the match reads. */
interface MatchSessionStores {
  readonly timeline: Pick<typeof timelineStore, "getState" | "subscribe">;
  readonly audioOverrides: Pick<typeof audioOverrideStore, "getState" | "subscribe">;
}

/** The dependencies of the prompt. */
export interface MatchPromptDependencies extends MatchSessionStores {
  /** The autosave controller of the page: the match, the entry of the project, the discards. */
  readonly autosave: Pick<
    AutosaveController,
    "matchSourceAutosaves" | "projectEntry" | "isDiscarded"
  >;
  /**
   * Subscribes to the report of each import of a request that can match
   * (`subscribeMatchingImports` of the quit guard).
   */
  readonly imports: (listener: (report: ImportClipsReport) => void) => () => void;
  /** True when the prompt can show now: no other dialog, no flow, no quit, and no trim. */
  readonly canShow: () => boolean;
  /** Subscribes to each change that can change `canShow`. */
  readonly watch: MatchPromptSource;
  /**
   * Opens a project file through the quit guard (`requestOpenProject`). The answer is `blocked`
   * when the guard did not start the open, or when the open step stopped at once and changed
   * nothing.
   */
  readonly openProject: (
    path: string,
    options: OpenProjectOptions,
  ) => Promise<MatchContinueResult>;
  /** Restores an entry through the quit guard (`requestRestore`), with the same `blocked`. */
  readonly restore: (
    entry: RestoreEntry,
    options: RestoreProjectOptions,
  ) => Promise<MatchContinueResult>;
  /** Runs a task later. Defaults to `queueMicrotask`. */
  readonly schedule?: (task: () => void) => void;
}

/** The match prompt of a page. */
export interface MatchPrompt {
  readonly store: StoreApi<MatchPromptState>;
  /**
   * Subscribes to the imports and to the stores of the session. Answers the function that stops
   * each subscription and drops the match. A second start while one runs does nothing more, and
   * answers a function that stops nothing.
   */
  readonly start: () => () => void;
  /** Selects the entry `id` of the prompt. Nothing for an entry that the prompt does not show. */
  readonly select: (id: string) => void;
  /**
   * Continue: closes the prompt, and starts the open or the restore of the selected entry with
   * the test of the match. The promise ends with the open or the restore. The match ends when the
   * open or the restore started. After `blocked` it stays, and the prompt shows again when it can.
   */
  readonly continueSelected: () => Promise<void>;
  /** Not Now: closes the prompt. Each entry stays. */
  readonly notNow: () => void;
  /**
   * Escape, or any other dismissal of the prompt: Not Now. With `shown`, it acts only while those
   * entries are still the entries of the prompt, so the dismissal that Radix sends after a button
   * does nothing.
   */
  readonly cancel: (shown?: readonly AutosaveMatchedEntry[]) => void;
  /**
   * Takes the entry `id` out of the answer of the match, as after a Delete of the Autosaves dialog
   * (ADR 089). The prompt closes when no entry is left.
   */
  readonly removeEntry: (id: string) => void;
}

/** The match that the prompt kept at the end of an import. */
interface KeptMatch {
  /** The content of the project at the end of the import. */
  readonly content: ProjectContent;
  /** The identifiers of the clips that the request added, in the order of the import. */
  readonly clipIds: readonly string[];
  /** The entries to show, or null while `match_source_autosaves` runs. */
  entries: readonly AutosaveMatchedEntry[] | null;
  /** The entry that Continue took last, which the prompt selects when it shows again. */
  selected: string | null;
  /** True from Continue until the guard answers: the prompt does not show meanwhile. */
  continuing: boolean;
}

/** True when two lists of identifiers are equal, in the same order. */
function sameIds(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((id, index) => id === b[index]);
}

/**
 * The sources of the match: the facts that `import_media` answered at this import, one for each
 * path, in the order of the import.
 */
export function matchSourcesOf(
  answers: readonly ImportMediaResult[],
): AutosaveMatchSource[] {
  const seen = new Set<string>();
  const sources: AutosaveMatchSource[] = [];
  for (const answer of answers) {
    if (seen.has(answer.path)) {
      continue;
    }
    seen.add(answer.path);
    sources.push({
      path: answer.path,
      size: answer.size,
      mtime: answer.mtime,
      ...(answer.fingerprint === undefined ? {} : { fingerprint: answer.fingerprint }),
    });
  }
  return sources;
}

/** Creates the match prompt over `dependencies`. It subscribes at `start`. */
export function createMatchPrompt(dependencies: MatchPromptDependencies): MatchPrompt {
  const schedule = dependencies.schedule ?? ((task) => queueMicrotask(task));
  const store = createStore<MatchPromptState>()(() => ({
    entries: null,
    selected: null,
  }));

  /** The match that holds, or null. */
  let match: KeptMatch | null = null;
  let queued = false;
  let releaseWatch: (() => void) | null = null;
  let running = false;

  const stopWatching = (): void => {
    releaseWatch?.();
    releaseWatch = null;
  };

  /** The content of the project now. */
  const contentNow = (): ProjectContent =>
    projectContentOf(
      dependencies.timeline.getState(),
      dependencies.audioOverrides.getState().overrides,
    );

  /**
   * True while the content of the project and the identifiers of the clips are the ones that
   * `kept` holds (ADR 089).
   */
  const holds = (kept: KeptMatch): boolean =>
    sameIds(
      dependencies.timeline.getState().clips.map((clip) => clip.id),
      kept.clipIds,
    ) && contentNow() === kept.content;

  /** Drops the match and its answer, and closes the prompt. */
  const dropMatch = (): void => {
    match = null;
    stopWatching();
    if (store.getState().entries !== null) {
      store.setState({ entries: null, selected: null });
    }
  };

  /** Shows the prompt for the answer of the match when it can, or waits for a change. */
  const update = (): void => {
    if (
      match === null ||
      match.entries === null ||
      match.continuing ||
      store.getState().entries !== null
    ) {
      stopWatching();
      return;
    }
    if (!dependencies.canShow()) {
      releaseWatch ??= dependencies.watch(request);
      return;
    }
    stopWatching();
    if (!holds(match)) {
      dropMatch();
      return;
    }
    const entries = match.entries;
    const first = entries[0];
    if (first === undefined) {
      dropMatch();
      return;
    }
    const kept = match.selected;
    store.setState({
      entries,
      selected: entries.some((entry) => entry.summary.id === kept)
        ? kept
        : first.summary.id,
    });
  };

  /** Queues one `update`, after the change that called it. */
  function request(): void {
    if (queued) {
      return;
    }
    queued = true;
    schedule(() => {
      queued = false;
      update();
    });
  }

  /** Drops the match when the content or the identifiers of the clips changed. */
  const testMatch = (): void => {
    if (match !== null && !holds(match)) {
      dropMatch();
    }
  };

  /** Sends the match of `kept`, and keeps its answer while the match holds. */
  const sendMatch = async (
    kept: KeptMatch,
    sources: readonly AutosaveMatchSource[],
  ): Promise<void> => {
    let result: AutosaveMatchResult;
    try {
      result = await dependencies.autosave.matchSourceAutosaves(sources);
    } catch (error) {
      result = {
        owner: false,
        status: "failed",
        entries: [],
        error: normalizeAutosaveCommandError(error),
      };
    }
    if (match !== kept) {
      return;
    }
    if (!holds(kept)) {
      dropMatch();
      return;
    }
    // A command that failed with some entries gives the entries that it got.
    const entries = filterMatchEntries(result.entries, {
      projectEntry: dependencies.autosave.projectEntry(),
      isDiscarded: (id) => dependencies.autosave.isDiscarded(id),
    });
    if (entries.length === 0) {
      match = null;
      return;
    }
    kept.entries = entries;
    request();
  };

  /** The report of an import of a request that can match, at the end of its turn. */
  const consider = (report: ImportClipsReport): void => {
    if (!report.startedEmpty || report.added.length === 0) {
      return;
    }
    const timeline = dependencies.timeline.getState();
    const overrides = dependencies.audioOverrides.getState().overrides;
    const clipIds = report.added.map((item) => item.clip.id);
    // ADR 089: no segment and no audio override, as the content of the project counts them.
    const named = new Set(timeline.clips.map((clip) => clip.sourceId));
    if (
      !sameIds(
        timeline.clips.map((clip) => clip.id),
        clipIds,
      ) ||
      liveSegments(timeline).length > 0 ||
      [...named].some((sourceId) => overrides[sourceId] !== undefined)
    ) {
      return;
    }
    dropMatch();
    const kept: KeptMatch = {
      content: projectContentOf(timeline, overrides),
      clipIds,
      entries: null,
      selected: null,
      continuing: false,
    };
    match = kept;
    void sendMatch(kept, matchSourcesOf(report.added.map((item) => item.answer)));
  };

  /** Closes the prompt and answers its entries, or null when it does not show. */
  const close = (): readonly AutosaveMatchedEntry[] | null => {
    const entries = store.getState().entries;
    if (entries === null) {
      return null;
    }
    dropMatch();
    return entries;
  };

  return {
    store,
    start: () => {
      if (running) {
        return () => undefined;
      }
      running = true;
      const releases = [
        dependencies.imports(consider),
        dependencies.timeline.subscribe(testMatch),
        dependencies.audioOverrides.subscribe(testMatch),
      ];
      return () => {
        running = false;
        for (const release of releases) {
          release();
        }
        dropMatch();
      };
    },
    select: (id) => {
      const entries = store.getState().entries;
      if (entries?.some((entry) => entry.summary.id === id) === true) {
        store.setState({ selected: id });
      }
    },
    continueSelected: async () => {
      const kept = match;
      const { entries, selected } = store.getState();
      if (entries === null || kept === null) {
        return;
      }
      const entry = entries.find((item) => item.summary.id === selected) ?? entries[0];
      if (entry === undefined) {
        return;
      }
      // The prompt closes before the open starts, so React draws the closed dialog before the
      // open step tests for another dialog of the window, which it does after a wait of its own.
      // The match stays until the guard answers.
      kept.continuing = true;
      kept.selected = entry.summary.id;
      stopWatching();
      store.setState({ entries: null, selected: null });
      // A match that was dropped never holds again: an edit drops it (`testMatch`), and an Undo
      // can give back the same clips and content, but not the match.
      const options = { holds: () => match === kept && holds(kept) };
      const action = matchContinueAction(entry);
      let started = true;
      try {
        const result =
          action.kind === "openFile"
            ? await dependencies.openProject(action.file, {
                ...options,
                expected: action.expected,
              })
            : await dependencies.restore(action.entry, options);
        started = result.status !== "blocked";
      } catch {
        // The guard and the open step do not reject. After a rejection the prompt does not
        // show again for the match.
      }
      kept.continuing = false;
      if (match !== kept) {
        // A change of the session, a new match or the stop of the prompt dropped it meanwhile.
        return;
      }
      if (!started) {
        // Nothing started, so nothing used up the match: the prompt shows again when it can,
        // while the match holds (`update`).
        request();
        return;
      }
      // ADR 089: an open or a restore that started, and that then stopped, does not show the
      // prompt again for the match.
      match = null;
    },
    notNow: () => {
      close();
    },
    cancel: (shown) => {
      const entries = store.getState().entries;
      if (entries === null || (shown !== undefined && shown !== entries)) {
        return;
      }
      close();
    },
    removeEntry: (id) => {
      const kept = match;
      if (kept?.entries == null) {
        return;
      }
      const rest = kept.entries.filter((entry) => entry.summary.id !== id);
      if (rest.length === kept.entries.length) {
        return;
      }
      const first = rest[0];
      if (first === undefined) {
        dropMatch();
        return;
      }
      kept.entries = rest;
      const { entries, selected } = store.getState();
      if (entries !== null) {
        store.setState({
          entries: rest,
          selected: rest.some((entry) => entry.summary.id === selected)
            ? selected
            : first.summary.id,
        });
      }
    },
  };
}

/** The facts that `canShowMatchPrompt` reads. */
export interface MatchPromptFacts {
  /** The quit guard takes a request: no prompt of its own, no flow, and no quit (`canOpen`). */
  readonly guardFree: boolean;
  /** The project dialog shows (the store of the open step is not idle). */
  readonly projectDialogOpen: boolean;
  /** The dialog of a save that failed shows. */
  readonly saveErrorOpen: boolean;
  /** The export dialog shows. */
  readonly exportDialogOpen: boolean;
  /** The Autosaves dialog shows (ADR 089). */
  readonly autosavesDialogOpen: boolean;
  /** The Recognize Speech dialog shows (ADR 085). */
  readonly recognizeSpeechDialogOpen: boolean;
  /**
   * A Save Subtitles runs, or its error dialog shows (ADR 085, `isSubtitleSaveActive`). A save
   * runs until its answer reaches the page, also after Rust closed the save dialog of the system.
   * The end of a save that failed opens the error dialog in the same change of the store, so the
   * prompt cannot show between the save dialog and the error dialog.
   */
  readonly subtitleSaveActive: boolean;
  /**
   * An open step of the export waits before it opens the export dialog, as while it checks the
   * source (`isExportOpenStepWaiting`).
   */
  readonly exportOpenStepWaiting: boolean;
  /**
   * A native context menu is open, or its choice is pending after its popup reply
   * (`isChoicePending`), so the item that the user chose can still run.
   */
  readonly nativeMenuOpen: boolean;
  /**
   * Another dialog of the window, as the open step tests it (`isOtherDialogOpen`): a modal layer
   * of the page, a native context menu, a file dialog of the system, or a trim of a segment edge.
   */
  readonly otherDialogOpen: boolean;
}

/**
 * True when the match prompt can show. The stores of the dialogs of the main window say that a
 * dialog opens before React draws it, so a prompt never opens over a dialog that is about to show.
 */
export function canShowMatchPrompt(facts: MatchPromptFacts): boolean {
  return (
    facts.guardFree &&
    !facts.projectDialogOpen &&
    !facts.saveErrorOpen &&
    !facts.exportDialogOpen &&
    !facts.autosavesDialogOpen &&
    !facts.recognizeSpeechDialogOpen &&
    !facts.subtitleSaveActive &&
    !facts.exportOpenStepWaiting &&
    !facts.nativeMenuOpen &&
    !facts.otherDialogOpen
  );
}

/** Subscribes `listener` to each source, and answers one function that stops them all. */
export function watchEach(
  sources: readonly MatchPromptSource[],
  listener: () => void,
): () => void {
  const releases = sources.map((source) => source(listener));
  return () => {
    for (const release of releases) {
      release();
    }
  };
}

/**
 * Calls `listener` after each change of the document that can open or close a modal layer: an
 * element that the body gains or loses, and a change of `data-state` or `role`. Nothing outside a
 * document.
 */
function watchDocument(listener: () => void): () => void {
  if (typeof document === "undefined" || typeof MutationObserver === "undefined") {
    return () => undefined;
  }
  const observer = new MutationObserver(() => {
    listener();
  });
  observer.observe(document.body, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["data-state", "role"],
  });
  return () => {
    observer.disconnect();
  };
}

/** The dependencies of the match prompt of the page. */
function pageMatchPromptDependencies(): MatchPromptDependencies {
  return {
    autosave: autosaveController,
    timeline: timelineStore,
    audioOverrides: audioOverrideStore,
    imports: (listener) => quitGuard.subscribeMatchingImports(listener),
    canShow: () =>
      canShowMatchPrompt({
        guardFree: quitGuard.canOpen(),
        projectDialogOpen: quitGuard.openStep.store.getState().phase.kind !== "idle",
        saveErrorOpen: projectSaveErrorStore.getState().error !== null,
        exportDialogOpen: exportPanelStore.getState().open,
        autosavesDialogOpen: isAutosavesDialogOpen(autosavesDialogStore.getState()),
        recognizeSpeechDialogOpen: isRecognizeSpeechDialogOpen(
          recognizeSpeechDialogStore.getState(),
        ),
        subtitleSaveActive: isSubtitleSaveActive(subtitleSaveStore.getState()),
        exportOpenStepWaiting: isExportOpenStepWaiting(),
        nativeMenuOpen:
          nativeContextMenuState.isOpen() || nativeContextMenuState.isChoicePending(),
        otherDialogOpen: isOtherDialogOpen(),
      }),
    watch: (listener) =>
      watchEach(
        [
          (next) => quitGuard.subscribe(next),
          (next) => quitGuard.openStep.store.subscribe(next),
          (next) => projectSaveErrorStore.subscribe(next),
          (next) => exportPanelStore.subscribe(next),
          (next) => autosavesDialogStore.subscribe(next),
          (next) => recognizeSpeechDialogStore.subscribe(next),
          (next) => subtitleSaveStore.subscribe(next),
          subscribeExportOpenStep,
          (next) => segmentTrimSession.subscribe(next),
          subscribeSystemFileDialog,
          (next) => nativeContextMenuState.subscribe(next),
          watchDocument,
        ],
        listener,
      ),
    openProject: (path, options) => quitGuard.requestOpenProject(path, options),
    restore: (entry, options) => quitGuard.requestRestore(entry, options),
  };
}

/** The match prompt of the page. `MatchPromptDialog` shows it. */
export const matchPrompt: MatchPrompt = createMatchPrompt(
  pageMatchPromptDependencies(),
);

/**
 * Starts the match prompt of the page. The application shell calls it in an effect, and the
 * answer stops it.
 */
export function startMatchPrompt(): () => void {
  return matchPrompt.start();
}
