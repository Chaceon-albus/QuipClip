/**
 * Pure rules of the Speech tab of the Settings window (ADR 085): the radio button and the state
 * of each engine, the engine that the tab selects, and what the tab shows for the model, its
 * download and its removal. Windows has one engine, so the tab shows no radio button there
 * (ADR 092).
 *
 * Like the other presenters, it returns catalog keys and never calls the i18n runtime.
 */

import {
  effectiveSpeechEngine,
  isSpeechEngineAvailable,
} from "@/features/speech/effectiveEngine";
import type { SpeechEnginePhase } from "@/features/speech/store";
import {
  SPEECH_ENGINES,
  type AppleSpeechReason,
  type SpeechEngine,
  type SpeechEngineChoice,
  type SpeechEngineStatus,
  type SpeechModelState,
} from "@/features/speech/types";
import type {
  SpeechModelConfirmed,
  SpeechModelInstallErrorCode,
  SpeechModelInstallPhase,
  SpeechModelInstallState,
  SpeechModelOfferState,
  SpeechModelRemovalState,
  SpeechModelRemoveErrorCode,
} from "@/features/speech/model";
import { formatCacheSize } from "./waveformCachePresenter";

/**
 * The engine whose radio button the tab selects: the stored engine, also when it is not
 * available, or with `automatic` the engine that QuipClip uses, which is null when no engine is
 * available or the state is not known yet.
 */
export function selectedSpeechEngine(
  choice: SpeechEngineChoice,
  status: SpeechEngineStatus | null,
): SpeechEngine | null {
  return choice === "automatic" ? effectiveSpeechEngine(choice, status) : choice;
}

export type SpeechEngineNameKey = `settings.speech.engine.${SpeechEngine}`;

/** The state line of an engine: available, or the reason that the state of the engines gives. */
export type SpeechEngineStateKey =
  | "settings.speech.available"
  | `settings.speech.reason.${AppleSpeechReason}`
  | "settings.speech.reason.modelMissing"
  | "settings.speech.reason.modelIncomplete";

/** One radio button of the engines. */
export interface SpeechEngineRow {
  readonly engine: SpeechEngine;
  readonly nameKey: SpeechEngineNameKey;
  readonly selected: boolean;
  /** True when the engine is not available, so its radio button takes no click. */
  readonly disabled: boolean;
  readonly stateKey: SpeechEngineStateKey;
  /** The diagnostic of `probeFailed`, untranslated (ADR 011), else null. */
  readonly detail: string | null;
}

/** A note below the engines about the engine that QuipClip uses. */
export type SpeechEngineNoteKey =
  "settings.speech.noEngine" | `settings.speech.fallback.${SpeechEngine}`;

/** The text under the heading of the engines. */
export type SpeechEnginesHintKey =
  "settings.speech.hint" | "settings.speech.hintWindows";

/**
 * The text under the heading of the engines, which the tab shows in each state. `macOS` is true on
 * macOS (`isMacOS`), where the text asks the user to select an engine. On Windows, the text names
 * the one engine and the hardware that it uses (ADR 092).
 */
export function speechEnginesHintKey(macOS: boolean): SpeechEnginesHintKey {
  return macOS ? "settings.speech.hint" : "settings.speech.hintWindows";
}

/** What the tab shows for the engines. */
export type SpeechEnginesView =
  /** The first read of the state of the engines has not ended. */
  | { readonly kind: "loading" }
  /** The read failed, and no earlier read gave a state. */
  | { readonly kind: "failed" }
  | {
      readonly kind: "ready";
      /**
       * One row for each engine on macOS, in the order of `SPEECH_ENGINES`. No row on Windows,
       * where the user has no engine to select.
       */
      readonly rows: readonly SpeechEngineRow[];
      /** Always null on Windows: the state line of the model says what the user needs. */
      readonly noteKey: SpeechEngineNoteKey | null;
      /**
       * True when the last read failed. The tab then shows the state of an earlier read, or, for
       * the model, a state that an operation of this window confirmed after that read
       * (`shownSpeechEngineStatus`).
       */
      readonly loadFailed: boolean;
    };

/** The state line of `engine`. */
function engineStateKey(
  status: SpeechEngineStatus,
  engine: SpeechEngine,
): SpeechEngineStateKey {
  if (isSpeechEngineAvailable(status, engine)) {
    return "settings.speech.available";
  }
  if (engine === "funAsrNano") {
    return status.funAsrNano.model === "incomplete"
      ? "settings.speech.reason.modelIncomplete"
      : "settings.speech.reason.modelMissing";
  }
  const apple = status.appleSpeech;
  // `available` is false here, so the state carries a reason.
  return apple.available
    ? "settings.speech.available"
    : `settings.speech.reason.${apple.reason}`;
}

/** The diagnostic of `probeFailed` of `engine`, else null. */
function engineDetail(status: SpeechEngineStatus, engine: SpeechEngine): string | null {
  const apple = status.appleSpeech;
  if (engine !== "appleSpeech" || apple.available || apple.reason !== "probeFailed") {
    return null;
  }
  return apple.detail ?? null;
}

/**
 * The note about the engine that QuipClip uses: no engine is available, or the stored engine is
 * not available and QuipClip uses the other one. With `automatic`, when an engine is available,
 * the selected radio button already names the engine that QuipClip uses, so no note is needed
 * then.
 */
function engineNote(
  choice: SpeechEngineChoice,
  status: SpeechEngineStatus,
): SpeechEngineNoteKey | null {
  const effective = effectiveSpeechEngine(choice, status);
  if (effective === null) {
    return "settings.speech.noEngine";
  }
  if (choice !== "automatic" && choice !== effective) {
    return `settings.speech.fallback.${effective}`;
  }
  return null;
}

/**
 * What the tab shows for the engines, from the store of the engines and the stored choice. `macOS`
 * is true on macOS (`isMacOS`). On Windows, Fun-ASR-Nano is the only engine, so the tab shows no
 * radio button, no state line of an engine and no note (ADR 092). It still says that the state
 * loads or that a read failed.
 */
export function presentSpeechEngines(
  engines: {
    readonly status: SpeechEngineStatus | null;
    readonly phase: SpeechEnginePhase;
  },
  choice: SpeechEngineChoice,
  macOS: boolean,
): SpeechEnginesView {
  const { status, phase } = engines;
  if (status === null) {
    // `unsupported` does not come on macOS or Windows, the only platforms that show the tab.
    return phase === "error" || phase === "unsupported"
      ? { kind: "failed" }
      : { kind: "loading" };
  }
  const loadFailed = phase === "error";
  if (!macOS) {
    return { kind: "ready", rows: [], noteKey: null, loadFailed };
  }
  const selected = selectedSpeechEngine(choice, status);
  return {
    kind: "ready",
    rows: SPEECH_ENGINES.map((engine) => ({
      engine,
      nameKey: `settings.speech.engine.${engine}`,
      selected: engine === selected,
      disabled: !isSpeechEngineAvailable(status, engine),
      stateKey: engineStateKey(status, engine),
      detail: engineDetail(status, engine),
    })),
    noteKey: engineNote(choice, status),
    loadFailed,
  };
}

/**
 * The errors after which a new attempt can succeed with the same files: the network, a busy model,
 * the disk, or a fault of the application, as in ADR 059. After a wrong size or a wrong SHA-256,
 * the same URL gives the same bytes, so the tab offers no Try Again.
 */
const RETRY_CODES: ReadonlySet<SpeechModelInstallErrorCode> = new Set([
  "busy",
  "networkFailed",
  "httpStatus",
  "workDirectoryUnavailable",
  "writeFailed",
  "commandExecutionFailed",
  "invalidResponse",
]);

export type SpeechModelStateKey = `settings.speechModel.state.${SpeechModelState}`;

export type SpeechModelPhaseKey =
  | "settings.speechModel.phase.preparing"
  | `settings.speechModel.phase.${SpeechModelInstallPhase}`;

export type SpeechModelInstallMessageKey =
  `speechModelInstallError.${SpeechModelInstallErrorCode}`;

export type SpeechModelRemoveMessageKey =
  `speechModelRemoveError.${SpeechModelRemoveErrorCode}`;

/** What the tab shows for the install. */
export type SpeechModelInstallView =
  | { readonly kind: "none" }
  | {
      readonly kind: "running";
      readonly phaseKey: SpeechModelPhaseKey;
      readonly values: Record<string, string>;
      /** 0 to 100 during the download, else null for the indeterminate bar. */
      readonly percent: number | null;
      /**
       * False in the `install` step: Rust reads the cancel for the last time before it reports
       * that step, so the tab offers no Cancel Download then.
       */
      readonly cancelable: boolean;
      readonly cancelRequested: boolean;
    }
  | { readonly kind: "installed" }
  | { readonly kind: "canceled" }
  | {
      readonly kind: "failed";
      /**
       * The heading above the message, or null for `alreadyInstalled`, whose message says alone
       * that QuipClip did not download the model.
       */
      readonly headingKey: "settings.speechModel.failed" | null;
      readonly messageKey: SpeechModelInstallMessageKey;
      readonly detail: string | null;
      /** True when Try Again starts a new install of the offer that the user agreed to. */
      readonly retry: boolean;
    };

/** What the tab shows for the removal. */
export type SpeechModelRemovalView =
  | { readonly kind: "none" }
  | { readonly kind: "running" }
  /** Only a screen reader hears it: the state line of the model shows the result. */
  | { readonly kind: "removed" }
  | {
      readonly kind: "failed";
      readonly messageKey: SpeechModelRemoveMessageKey;
      readonly detail: string | null;
    };

/** A button of the model. */
export interface SpeechModelButton {
  readonly disabled: boolean;
}

/** What the tab shows for the model. */
export interface SpeechModelView {
  /** The state line of the model, or null while the state of the engines is not known. */
  readonly stateKey: SpeechModelStateKey | null;
  /** Download Model…, or null when the tab does not offer the download. */
  readonly download: SpeechModelButton | null;
  /** Remove Model…, or null when the tab does not offer the removal. */
  readonly remove: SpeechModelButton | null;
  /** The failure of the last read of the offer, or null. */
  readonly offerError: {
    readonly messageKey: SpeechModelInstallMessageKey;
    readonly detail: string | null;
  } | null;
  readonly install: SpeechModelInstallView;
  readonly removal: SpeechModelRemovalView;
}

/** The view of the install. */
function presentInstall(
  model: SpeechModelState | null,
  offer: SpeechModelOfferState,
  install: SpeechModelInstallState,
  removalRunning: boolean,
  locale: string,
): SpeechModelInstallView {
  switch (install.status) {
    case "idle":
      return { kind: "none" };
    case "running": {
      const cancelRequested = install.cancelRequested;
      if (install.phase === null) {
        return {
          kind: "running",
          phaseKey: "settings.speechModel.phase.preparing",
          values: {},
          percent: null,
          cancelable: true,
          cancelRequested,
        };
      }
      if (install.phase === "download") {
        // The message of the download always gets its two sizes. A total of 0 gives the
        // indeterminate bar.
        const received = install.received ?? 0;
        const total = install.total ?? 0;
        return {
          kind: "running",
          phaseKey: "settings.speechModel.phase.download",
          values: {
            received: formatCacheSize(received, locale),
            total: formatCacheSize(total, locale),
          },
          percent: total > 0 ? Math.min(100, (received / total) * 100) : null,
          cancelable: true,
          cancelRequested,
        };
      }
      return {
        kind: "running",
        phaseKey: "settings.speechModel.phase.install",
        values: {},
        percent: null,
        cancelable: false,
        cancelRequested,
      };
    }
    case "installed":
      return { kind: "installed" };
    case "canceled":
      return { kind: "canceled" };
    case "failed":
      return {
        kind: "failed",
        headingKey:
          install.code === "alreadyInstalled" ? null : "settings.speechModel.failed",
        messageKey: `speechModelInstallError.${install.code}`,
        detail: install.detail,
        retry:
          RETRY_CODES.has(install.code) &&
          model !== null &&
          model !== "available" &&
          !removalRunning &&
          offer.status === "ready",
      };
  }
}

/** The view of the removal. */
function presentRemoval(removal: SpeechModelRemovalState): SpeechModelRemovalView {
  switch (removal.status) {
    case "idle":
      return { kind: "none" };
    case "running":
      return { kind: "running" };
    case "removed":
      return { kind: "removed" };
    case "failed":
      return {
        kind: "failed",
        messageKey: `speechModelRemoveError.${removal.code}`,
        detail: removal.detail,
      };
  }
}

/**
 * What the tab shows for the model. `status` is the shown state (`shownSpeechEngineStatus`).
 *
 * The tab offers Download Model… while the model is not available, and Remove Model… while the
 * model is available or `incomplete`. While an install runs, its progress takes the place of the
 * buttons. While a removal runs, the buttons stay and are disabled. So no button starts a second
 * install or a removal while one runs. While the offer loads, Download Model… and Remove Model…
 * are disabled, so the tab starts no removal while its read of the offer is in flight. A read
 * that the tab gave up, when it hid, can still run in Rust, and the store ignores its answer.
 * After an install that ended with success, the tab shows its result and no Download Model….
 * After a failure with Try Again, Try Again takes the place of Download Model…, so one button
 * starts the next attempt.
 */
export function presentSpeechModel(
  status: SpeechEngineStatus | null,
  state: {
    readonly offer: SpeechModelOfferState;
    readonly install: SpeechModelInstallState;
    readonly removal: SpeechModelRemovalState;
  },
  locale: string,
): SpeechModelView {
  const model = status?.funAsrNano.model ?? null;
  const installRunning = state.install.status === "running";
  const removalRunning = state.removal.status === "running";
  const install = presentInstall(
    model,
    state.offer,
    state.install,
    removalRunning,
    locale,
  );
  const downloadOffered =
    model !== null &&
    model !== "available" &&
    install.kind !== "running" &&
    install.kind !== "installed" &&
    !(install.kind === "failed" && install.retry);
  const removeOffered =
    (model === "available" || model === "incomplete") && !installRunning;
  return {
    stateKey: model === null ? null : `settings.speechModel.state.${model}`,
    download: downloadOffered
      ? { disabled: removalRunning || state.offer.status === "loading" }
      : null,
    remove: removeOffered
      ? { disabled: removalRunning || state.offer.status === "loading" }
      : null,
    offerError:
      state.offer.status === "failed" && !installRunning
        ? {
            messageKey: `speechModelInstallError.${state.offer.code}`,
            detail: state.offer.detail,
          }
        : null,
    install,
    removal: presentRemoval(state.removal),
  };
}

/**
 * The model state that the tab shows: the state that an operation of this window confirmed, while
 * the state of the engines comes from a read asked before that operation ended, and else the
 * state of the engines. A read asked after the operation ended can give any state, as when
 * another copy of QuipClip changed the model since. See `features/speech/model/store.ts`. Null
 * while the state is not known.
 */
export function shownSpeechModelState(
  status: SpeechEngineStatus | null,
  statusRead: number,
  confirmed: SpeechModelConfirmed | null,
): SpeechModelState | null {
  if (status === null) {
    return null;
  }
  return confirmed !== null && statusRead < confirmed.read
    ? confirmed.model
    : status.funAsrNano.model;
}

/**
 * The state of the engines that the tab shows, for the rows of the engines and for the model:
 * the state of the store with the model state of `shownSpeechModelState`. The same object when
 * the model state is the same.
 */
export function shownSpeechEngineStatus(
  status: SpeechEngineStatus | null,
  statusRead: number,
  confirmed: SpeechModelConfirmed | null,
): SpeechEngineStatus | null {
  const model = shownSpeechModelState(status, statusRead, confirmed);
  if (status === null || model === null || model === status.funAsrNano.model) {
    return status;
  }
  return { ...status, funAsrNano: { ...status.funAsrNano, model } };
}

/**
 * True when the shown model state makes the result of the last install out of date, so the tab
 * drops it (`dismissResult`). A state that is not known yet changes nothing.
 *
 * A finished install says that the model is there. `alreadyInstalled` says that the check of
 * availability, which the start runs after it took the lock of the model, found the model. A
 * shown state with no available model makes them out of date, and the tab can offer the download
 * again. A cancel and the other failures say nothing about availability. A shown state with an
 * available model makes them out of date: the tab then offers no new install, so their message
 * and Try Again no longer apply.
 */
export function isSpeechModelInstallResultStale(
  model: SpeechModelState | null,
  install: SpeechModelInstallState,
): boolean {
  if (model === null) {
    return false;
  }
  switch (install.status) {
    case "installed":
      return model !== "available";
    case "failed":
      return install.code === "alreadyInstalled"
        ? model !== "available"
        : model === "available";
    case "canceled":
      return model === "available";
    case "idle":
    case "running":
      return false;
  }
}

/**
 * True when the shown model state makes the result of the last removal out of date, so the tab
 * drops it (`dismissRemoval`): a removal that ended with success, when the model is no longer
 * missing, and a failed removal, when the model is missing.
 */
export function isSpeechModelRemovalResultStale(
  model: SpeechModelState | null,
  removal: SpeechModelRemovalState,
): boolean {
  if (model === null) {
    return false;
  }
  switch (removal.status) {
    case "removed":
      return model !== "missing";
    case "failed":
      return model === "missing";
    case "idle":
    case "running":
      return false;
  }
}

/**
 * True while the confirm action of a confirmation of the tab can start its operation: its dialog
 * is open, and it has what it confirms (`ready`), as the offer that the consent dialog shows, or
 * a removal that the tab offers and has not disabled. Radix keeps a closed dialog mounted, with
 * its buttons, while it animates the close, so a closed dialog must disable its confirm action.
 */
export function isSpeechConfirmEnabled(open: boolean, ready: boolean): boolean {
  return open && ready;
}

/**
 * True while a confirmation of the tab, the consent dialog or the removal confirmation, may stay
 * open: the tab shows, and it still offers the operation that the confirmation starts. A
 * confirmation left open on a hidden tab could start an operation whose progress does not show.
 */
export function isSpeechConfirmationShown(visible: boolean, offered: boolean): boolean {
  return visible && offered;
}

/** What the live region of the tab says: how an install or a removal ended. */
export type SpeechModelAnnouncementKey =
  | "settings.speechModel.installed"
  | "settings.speechModel.canceled"
  | "settings.speechModel.removed";

/** The kinds of the results of the install and of the removal that the tab shows. */
export interface SpeechModelResultKinds {
  readonly install: SpeechModelInstallView["kind"];
  readonly removal: SpeechModelRemovalView["kind"];
}

/**
 * The announcement after the results changed from `previous` to `next`: an install that ended
 * with success or with a cancel, and a removal that ended with success. A new operation clears
 * it. A failure has a notice with the alert role, so it has no announcement. Each other change
 * keeps `announced`.
 */
export function nextSpeechModelAnnouncement(
  previous: SpeechModelResultKinds,
  next: SpeechModelResultKinds,
  announced: SpeechModelAnnouncementKey | null,
): SpeechModelAnnouncementKey | null {
  if (next.install !== previous.install) {
    if (next.install === "running") {
      return null;
    }
    if (previous.install === "running") {
      if (next.install === "installed") {
        return "settings.speechModel.installed";
      }
      return next.install === "canceled" ? "settings.speechModel.canceled" : null;
    }
  }
  if (next.removal !== previous.removal) {
    if (next.removal === "running") {
      return null;
    }
    if (previous.removal === "running") {
      return next.removal === "removed" ? "settings.speechModel.removed" : null;
    }
  }
  return announced;
}

/**
 * The key that the live region says now: `announced` while the result that it names still shows,
 * and null after the tab dropped that result as out of date. The tab translates the key when it
 * renders, so the text follows the language.
 */
export function speechModelAnnouncementKey(
  announced: SpeechModelAnnouncementKey | null,
  kinds: SpeechModelResultKinds,
): SpeechModelAnnouncementKey | null {
  switch (announced) {
    case "settings.speechModel.installed":
      return kinds.install === "installed" ? announced : null;
    case "settings.speechModel.canceled":
      return kinds.install === "canceled" ? announced : null;
    case "settings.speechModel.removed":
      return kinds.removal === "removed" ? announced : null;
    case null:
      return null;
  }
}
