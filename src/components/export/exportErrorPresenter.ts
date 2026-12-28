/**
 * Pure presenter for translating an export error into an i18next key for the export dialog,
 * for the notice that shows a failed or canceled export or a failed Stop request, and for
 * the action that offers the way out of a failure.
 *
 * Follows the presenter pattern from `src/components/settings/settingsErrorPresenter.ts`.
 */

import { isExportRunLive } from "@/features/export/runState";
import {
  EXPORT_ERROR_CODES,
  type ExportError,
  type ExportErrorCode,
} from "@/features/export/types";
import type { SettingsSection } from "@/features/settings/panelStore";

/**
 * Translation key and optional interpolation values for an export error, ready for `t()`.
 */
export type ExportErrorView = {
  key: string;
  values?: Record<string, string | number>;
};

/**
 * The action that the failed panel offers beside Close.
 *
 * - `openSettings`: the fix is in the settings. The Settings window opens at `section`, and
 *   the export dialog stays on the failed panel.
 * - `backToSetup`: another file name, another folder, another preset, or a second attempt
 *   can succeed. The export dialog goes back to the setup step of ADR 024.
 * - `null`: no action in the export dialog or in the settings can repair the cause, so the
 *   panel offers Close only.
 */
export type ExportErrorRecovery =
  { kind: "openSettings"; section: SettingsSection } | { kind: "backToSetup" } | null;

const OPEN_FFMPEG_SETTINGS = { kind: "openSettings", section: "ffmpeg" } as const;
const OPEN_PRESET_SETTINGS = { kind: "openSettings", section: "presets" } as const;
const BACK_TO_SETUP = { kind: "backToSetup" } as const;

/**
 * The recovery of each export error code. The `Record` type makes a new code in
 * `EXPORT_ERROR_CODES` a compile error here until it has a recovery.
 */
const EXPORT_ERROR_RECOVERY: Readonly<Record<ExportErrorCode, ExportErrorRecovery>> = {
  // The request carries the whole preset (ADR 024). Rust refuses a preset that fails the
  // rules of the settings file, and the flow reports a selected id that the settings no
  // longer hold. The Presets tab holds what the export needs for both.
  invalidPreset: OPEN_PRESET_SETTINGS,
  presetNotFound: OPEN_PRESET_SETTINGS,

  // The FFmpeg tab sets the executable pair and shows which encoders work.
  ffmpegPairMissing: OPEN_FFMPEG_SETTINGS,
  ffprobeSpawnFailed: OPEN_FFMPEG_SETTINGS,
  ffmpegSpawnFailed: OPEN_FFMPEG_SETTINGS,
  encoderUnavailable: OPEN_FFMPEG_SETTINGS,
  // The installed FFmpeg reads no filter graph from a file (ADR 055). Another build fixes it.
  graphFileUnsupported: OPEN_FFMPEG_SETTINGS,
  // The installed FFmpeg cannot export audio whose format changes (ADR 098). A later one can.
  audioFormatChangeUnsupported: OPEN_FFMPEG_SETTINGS,
  // The installed FFmpeg could wait for ever (ADR 102). Another version mostly fails at the same place, so
  // only another choice of segments on the timeline helps.
  pictureFormatChangeUnsupported: null,

  // The destination: another name or another folder can succeed.
  outputPathInvalid: BACK_TO_SETUP,
  outputDirectoryMissing: BACK_TO_SETUP,
  outputEqualsSource: BACK_TO_SETUP,
  outputNotWritable: BACK_TO_SETUP,
  outputReadOnly: BACK_TO_SETUP,
  outputRenameFailed: BACK_TO_SETUP,
  dialogFailed: BACK_TO_SETUP,
  // Another run of the batch writes to the file. Another name or folder can succeed.
  outputAlreadyQueued: BACK_TO_SETUP,

  // The encode: another preset, or a second attempt, can succeed.
  ffmpegProcessFailed: BACK_TO_SETUP,
  frameCountMismatch: BACK_TO_SETUP,
  audioDurationMismatch: BACK_TO_SETUP,
  outputStreamsMismatch: BACK_TO_SETUP,

  // The stream choice: an export that writes the video can succeed from the same source.
  sourceHasNoAudio: BACK_TO_SETUP,
  // The gain of the Adjust switch (ADR 061): the setup step can take another gain, or the
  // switch can go off, and the export then applies the gain of the preset.
  invalidAudioGain: BACK_TO_SETUP,
  // An export of the video only can succeed, and so can In points nearer to the audio.
  audioGapTooLong: BACK_TO_SETUP,

  // A condition that can clear by itself: a share that stopped answering, a command that
  // did not reach the backend, or a cause that has no code.
  ffprobeTimedOut: BACK_TO_SETUP,
  preparationTimedOut: BACK_TO_SETUP,
  commandExecutionFailed: BACK_TO_SETUP,
  unknown: BACK_TO_SETUP,

  // The application quits, so nothing can start the export again.
  exportQueueClosed: null,

  // The fix is outside the export dialog and the settings: the application data or cache
  // directory, the source file, or the marked segments. A second attempt fails the same way.
  appDataUnavailable: null,
  workDirectoryUnavailable: null,
  ffprobeProcessFailed: null,
  ffprobeParseFailed: null,
  noSegments: null,
  // A selected segment changed after the action made its list (ADR 067). The user selects the
  // segments again, as for `noSegments`.
  selectedSegmentsChanged: null,
  tooManySegments: null,
  // The segments must come nearer to the order of their source on the timeline (ADR 055).
  piecesOutOfOrder: null,
  // The export must use fewer sources (ADR 055).
  tooManySources: null,
  invalidSources: null,
  invalidSegmentCount: null,
  invalidSegment: null,
  sourcePathInvalid: null,
  sourceNotFound: null,
  sourceNotFile: null,
  // The open step checks the file again and offers Re-import and Export anyway.
  sourceRevisionMismatch: BACK_TO_SETUP,
  // The audio track that the user chose is not in the file as the import found it (ADR 070). An
  // export of the video only does not read it, and a new import of the file has no override.
  audioStreamChanged: BACK_TO_SETUP,
  // The file is now of the other kind, with or without a video (ADR 109). The open step offers
  // Re-import when the file also has another size or modification time. The message tells the user
  // what to do in both cases. Export anyway gives this code again.
  sourceKindChanged: BACK_TO_SETUP,
  sourceFrameRateUnknown: null,
  sourceAudioRateUnknown: null,

  // The user stopped the export. This is a result, not a failure.
  canceled: null,
  // A confirmation with its own three actions, never the failed panel.
  sourceRevisionChanged: null,
};

/**
 * Re-narrows the code of `error` against `EXPORT_ERROR_CODES`, because the value crossed an
 * IPC boundary. An absent error, or a code absent from the catalog, becomes `"unknown"`.
 */
function knownCode(error: ExportError | null): ExportErrorCode {
  if (error === null) {
    return "unknown";
  }
  const rawCode: string = error.code;
  return (EXPORT_ERROR_CODES as readonly string[]).includes(rawCode)
    ? (rawCode as ExportErrorCode)
    : "unknown";
}

/**
 * Returns the recovery that the failed panel offers for `error`. See `ExportErrorRecovery`.
 *
 * An absent error, or a code absent from the catalog, takes the recovery of `"unknown"`,
 * which is the message that the panel shows for it.
 */
export function presentExportErrorRecovery(
  error: ExportError | null,
): ExportErrorRecovery {
  return EXPORT_ERROR_RECOVERY[knownCode(error)];
}

/**
 * Builds the translation key for `error`, or `null` when there is no error to show.
 *
 * The error's `code` is re-narrowed against `EXPORT_ERROR_CODES` defensively at this
 * boundary, falling back to the literal `"unknown"` if absent from the catalog.
 *
 * Three messages have a value, each from a limit that the OPEN step sets (ADR 055).
 * `tooManySegments` with a `pieceLimit` takes `exportError.tooManySegmentsLimit`, which names the
 * most pieces of an export. `tooManySources` with a `sourceLimit` takes
 * `exportError.tooManySourcesLimit`, which names the most sources of an export.
 * `piecesOutOfOrder` with an `inputLimit` takes `exportError.piecesOutOfOrderLimit`, which names
 * the most runs of an export. The same codes from the backend have no limit and take the message
 * of their code. The
 * optional `detail`, `exitCode` and `encoder` fields feed no message, and the error dialog
 * already shows `detail` raw. Every other code returns the key alone, matching
 * `settingsErrorPresenter`.
 */
export function presentExportError(error: ExportError | null): ExportErrorView | null {
  if (error === null) {
    return null;
  }

  const code = knownCode(error);
  if (code === "tooManySegments" && error.pieceLimit !== undefined) {
    return {
      key: "exportError.tooManySegmentsLimit",
      values: { limit: error.pieceLimit },
    };
  }
  if (code === "tooManySources" && error.sourceLimit !== undefined) {
    return {
      key: "exportError.tooManySourcesLimit",
      values: { limit: error.sourceLimit },
    };
  }
  if (code === "piecesOutOfOrder" && error.inputLimit !== undefined) {
    return {
      key: "exportError.piecesOutOfOrderLimit",
      values: { limit: error.inputLimit },
    };
  }
  return { key: `exportError.${code}` };
}

/**
 * The notice that shows how an export that did not finish ended, or that a Stop request
 * failed while the export continues.
 *
 * - `canceled`: the user stopped the export. This is not an error, so the notice is neutral,
 *   it is a `status`, it carries no diagnostic, and it offers no recovery.
 * - `failed`: the export stopped on an error. The notice is destructive, it is an `alert`, it
 *   carries the diagnostic text when the backend sent one, and it offers the recovery of its
 *   code.
 * - `stopFailed`: a Stop request failed, and the export continues (`isExportRunLive`). The
 *   request failed, and the export did not, so the notice is a warning and not destructive,
 *   as the bar of the run stays in the default tone. It is an `alert`, it carries the
 *   diagnostic text of the failed request, and it offers no recovery: the run is not over.
 */
export type ExportOutcomeView =
  | {
      kind: "canceled";
      tone: "neutral";
      role: "status";
      message: { key: "export.status.canceled" };
      detail: null;
      recovery: null;
    }
  | {
      kind: "failed";
      tone: "destructive";
      role: "alert";
      message: ExportErrorView;
      detail: string | null;
      recovery: ExportErrorRecovery;
    }
  | {
      kind: "stopFailed";
      tone: "warning";
      role: "alert";
      message: { key: "export.status.stopFailed" };
      detail: string | null;
      recovery: null;
    };

export interface ExportOutcomeInput {
  status: "failed" | "canceled";
  error: ExportError | null;
  /** The `tracking` field of the store. A `failed` that the store tracks is still live. */
  tracking: boolean;
}

/** The codes whose detail the outcome does not show. */
const DETAIL_HIDDEN_CODES: ReadonlySet<string> = new Set(["sourceRevisionMismatch"]);

/**
 * Presents the notice for an export that ended in `failed` or `canceled`, or for a `failed`
 * status that the store still tracks.
 *
 * A `failed` status that the store still tracks comes first. A Stop request failed, and the
 * backend still encodes, so the notice must not say that the export ended. The error code
 * cannot tell this case apart: the request failed at the IPC layer, which gives `unknown`.
 *
 * The store sets `canceled` exactly when the error code is `canceled`. The presenter accepts
 * either signal, so a canceled export never shows in the error style.
 *
 * The replacement confirmation for `sourceRevisionChanged` is not an outcome. The dialog
 * shows it with its own actions before it calls this presenter.
 */
export function presentExportOutcome({
  status,
  error,
  tracking,
}: ExportOutcomeInput): ExportOutcomeView {
  // An empty diagnostic carries nothing to show. The detail of `sourceRevisionMismatch` is the
  // id of the source in the request (ADR 053), which names nothing that the user knows: it is for
  // the log, and the message says what changed.
  const detail =
    error?.detail && !DETAIL_HIDDEN_CODES.has(error.code) ? error.detail : null;

  if (isExportRunLive({ status, tracking })) {
    return {
      kind: "stopFailed",
      tone: "warning",
      role: "alert",
      message: { key: "export.status.stopFailed" },
      detail,
      recovery: null,
    };
  }

  if (status === "canceled" || error?.code === "canceled") {
    return {
      kind: "canceled",
      tone: "neutral",
      role: "status",
      message: { key: "export.status.canceled" },
      detail: null,
      recovery: null,
    };
  }

  return {
    kind: "failed",
    tone: "destructive",
    role: "alert",
    message: presentExportError(error) ?? { key: "exportError.unknown" },
    detail,
    recovery: presentExportErrorRecovery(error),
  };
}

/**
 * True when the dialog shows the notice of `outcome`.
 *
 * The notice of a failed Stop request (`stopFailed`) hides while the next Stop request is
 * outstanding (`cancelRequested`). The Stop button then says "Stopping…", and "QuipClip
 * could not stop the export" beside it would contradict it. When that request fails too,
 * `cancelRequested` is false again, and the notice of the new failure shows. Every other
 * outcome always shows.
 */
export function showsOutcomeNotice(
  outcome: ExportOutcomeView,
  cancelRequested: boolean,
): boolean {
  return !(outcome.kind === "stopFailed" && cancelRequested);
}

const errorNoticeKeys = new WeakMap<ExportError, string>();
let errorNoticeCount = 0;

/**
 * A React key for the notice of `error`: the same for one error instance, and new for each
 * other instance. The store writes a new instance for each failure, also for two failed Stop
 * requests with the same code and text. A keyed notice therefore mounts again for the second
 * failure, and a screen reader announces its `alert` again.
 */
export function errorNoticeKey(error: ExportError | null): string {
  if (error === null) {
    return "no-error";
  }
  let key = errorNoticeKeys.get(error);
  if (key === undefined) {
    errorNoticeCount += 1;
    key = `error-${errorNoticeCount}`;
    errorNoticeKeys.set(error, key);
  }
  return key;
}
