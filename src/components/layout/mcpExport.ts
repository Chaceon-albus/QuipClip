/**
 * The export of an MCP client: the presets that it can choose, and the run of one export to a new file
 * with no dialog.
 *
 * The run uses the steps of the export flow (`ExportFlowController`, ADR 024), so the checks of the
 * segments, the limits and the revision of each source are the checks of the Export action, and a
 * changed file stops it. The request goes to the export queue (ADR 049), so the user sees the run and
 * can stop it as any other one. The flow reports to this module and not to the stores of the dialog, so
 * a refusal shows no error to the user, and the setup step of the user keeps its state.
 *
 * Rust validated the output path before the page got it. No result holds a path or a message: a failure
 * is a stable code.
 */

import { presentExportProgress } from "@/components/export/exportProgressPresenter";
import {
  presentSetupBlocker,
  resolveSetupPresetId,
} from "@/components/export/exportSetupPresenter";
import {
  canCopyAudio,
  createExportScopeStore,
  createSegmentListScope,
  exportComposeStore,
  exportOutputExtension,
  exportPanelStore,
  exportQueueStore,
  exportRecoveryGate,
  exportScopeStore,
  exportStore,
  exportStreamChoiceOf,
  hasPendingExportWork,
  isExportRunLive,
  normalizeExportError,
  resolveExportStreams,
  WHOLE_EXPORT_SCOPE,
  type ExportAudioMode,
  type ExportError,
  type ExportQueueStore,
  type ExportScope,
  type ExportScopeStore,
  type ExportState,
  type ExportStore,
  type ExportStreams,
} from "@/features/export";
import { exportScopeSourceFacts } from "@/features/export/outputSummary";
import { MAX_ID_TEXT, type WorkflowTask } from "@/features/mcpProject/workflow";
import {
  audioOverrideStore,
  mediaStore,
  readSourceRevision,
  type MediaSourceRevisionDescriptor,
} from "@/features/media";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import { settingsStore } from "@/features/settings";
import { isLosslessAudioEncoder } from "@/features/settings/audioCodecs";
import { validatePresetFields, type PresetFieldName } from "@/features/settings/limits";
import type { Preset, Settings } from "@/features/settings/types";
import { timelineStore } from "@/features/timeline";
import { findSelectedSegments } from "@/features/timeline/math";
import { splitFileName } from "@/lib/fileName";
import {
  createExportFlowController,
  isExportOpenStepWaiting,
} from "./exportFlowController";

/** The facts of a preset that a client can read. The encoder options stay in the editor. */
export interface McpExportPreset {
  readonly id: string;
  readonly name: string;
  readonly container: string;
  readonly defaultStreams: string;
  readonly videoEncoder: string;
  readonly audioEncoder: string;
}

export interface McpExportPresets {
  /** The preset of an export that names none, or null with no preset. */
  readonly activePresetId: string | null;
  readonly presets: readonly McpExportPreset[];
}

/** One export of a client. An absent field takes its value from the preset or from the source. */
export interface McpExportOptions {
  /** The absolute path of the new file, as Rust validated it. */
  readonly outputPath: string;
  readonly scope?: "all" | "selected";
  readonly presetId?: string;
  readonly streams?: ExportStreams;
  readonly audioMode?: ExportAudioMode;
  readonly audioGainTenthsDb?: number;
  /** The width and the height go together. */
  readonly width?: number;
  readonly height?: number;
  /** Whole frames per second. */
  readonly fps?: number;
  /** Kilobits per second. */
  readonly audioBitrate?: number;
}

/** The parts of the page that an export of a client uses. */
export interface McpExportDependencies {
  readonly exportStore: ExportStore;
  readonly queueStore: ExportQueueStore;
  /** Keeps the scope of the run, for Back in the export dialog (ADR 067). */
  readonly scopeStore: ExportScopeStore;
  readonly getSettings: () => Settings | null;
  readonly loadSettings: () => Promise<unknown>;
  readonly readSourceRevision: (path: string) => Promise<MediaSourceRevisionDescriptor>;
  /** True while the user sets up an export that a new run would replace in the dialog. */
  readonly isUserSettingUp: () => boolean;
}

/**
 * True while the export dialog shows the export store and no export runs or waits, and while the dialog
 * is about to open. A run that starts then would take the place of the setup step or of the result that
 * the user looks at.
 */
function isUserSettingUp(): boolean {
  return (
    isExportOpenStepWaiting() ||
    (exportPanelStore.getState().open &&
      !exportComposeStore.getState().composing &&
      !isExportRunLive(exportStore.getState()) &&
      !hasPendingExportWork(exportQueueStore.getState()))
  );
}

const PRODUCTION: McpExportDependencies = {
  exportStore,
  queueStore: exportQueueStore,
  scopeStore: exportScopeStore,
  getSettings: () => settingsStore.getState().settings,
  loadSettings: () => settingsStore.getState().loadSettingsIfMissing(),
  readSourceRevision,
  isUserSettingUp,
};

/** The random ID that a client gets for each preset ID that is too long for a request. */
const presetAliases = new Map<string, string>();

/**
 * The ID of a preset for a client. Only a settings file that somebody edited by hand has an ID that needs
 * an alias. The alias belongs to the whole ID and not to a place in the list, so it never names another
 * preset. It lasts as long as the page: after a reload, an old one names no preset.
 */
function clientPresetId(id: string): string {
  if (id.length <= MAX_ID_TEXT) {
    return id;
  }
  const alias = presetAliases.get(id) ?? crypto.randomUUID();
  presetAliases.set(id, alias);
  return alias;
}

/**
 * The presets of the settings, with no encoder option and no path. A client can ask before anything in
 * the page read the settings, so the list waits for them. It rejects when the page cannot read them,
 * because an empty list would say that the user has no preset.
 */
export async function listMcpExportPresets(
  page: Pick<McpExportDependencies, "getSettings" | "loadSettings"> = PRODUCTION,
): Promise<McpExportPresets> {
  await page.loadSettings();
  const settings = page.getSettings();
  if (settings === null) {
    throw new Error("The settings are not available.");
  }
  const activeId = resolveSetupPresetId(settings, null);
  return {
    activePresetId: activeId === null ? null : clientPresetId(activeId),
    presets: settings.presets.map(
      ({ id, name, container, defaultStreams, videoEncoder, audioEncoder }) => ({
        id: clientPresetId(id),
        name,
        container,
        defaultStreams,
        videoEncoder,
        audioEncoder,
      }),
    ),
  };
}

/** What the export writes, or the code of the reason why it cannot. */
type ExportPlan =
  | {
      readonly preset: Preset;
      readonly streams: ExportStreams;
      readonly audioMode: ExportAudioMode;
    }
  | { readonly failure: string };

/** The codes of the values that a client can change for one export. */
const OVERRIDE_FAILURES: Partial<Record<PresetFieldName, string>> = {
  audioBitrate: "invalidAudioBitrate",
  audioGainTenthsDb: "invalidAudioGain",
  resolution: "invalidResolution",
  frameRate: "invalidFrameRate",
};

/**
 * The preset, the streams and the audio mode of the export, with the rules of the setup step. The
 * preset is a copy with the values of the client, and nothing writes it to the settings.
 *
 * A value that the export would not use is refused, so the client does not take it as applied.
 */
function planExport(
  options: McpExportOptions,
  settings: Settings,
  scope: ExportScope,
): ExportPlan {
  const activeId = resolveSetupPresetId(settings, null);
  const stored = settings.presets.find(({ id }) =>
    options.presetId === undefined
      ? id === activeId
      : clientPresetId(id) === options.presetId,
  );
  if (stored === undefined) {
    return { failure: "presetNotFound" };
  }

  const facts = exportScopeSourceFacts({
    probe: attachedMediaStore.getState().media?.probe ?? null,
    timeline: timelineStore.getState(),
    scope,
    imported: mediaStore.getState().sources,
    audioOverrides: audioOverrideStore.getState().overrides,
  });
  // An audio source gives audio only, and a source with no audio gives video only (ADR 036, ADR 109).
  const streams = resolveExportStreams(
    exportStreamChoiceOf(options.streams ?? stored.defaultStreams),
    facts.output,
  );
  // Only the default of the preset adapts to the source. The streams that the client names are all
  // written, or the export does not start.
  if (options.streams !== undefined && options.streams !== streams) {
    return {
      failure: streams === "audioOnly" ? "sourceHasNoVideo" : "sourceHasNoAudio",
    };
  }
  if (presentSetupBlocker(stored, streams) !== null) {
    return { failure: "containerMismatch" };
  }
  // The backend keeps the extension of the path, so it must be the one of the output (ADR 036).
  const { extension } = splitFileName(options.outputPath);
  if (
    extension.toLowerCase() !== `.${exportOutputExtension(stored.container, streams)}`
  ) {
    return { failure: "outputExtensionMismatch" };
  }

  const { width, height, fps, audioBitrate, audioGainTenthsDb } = options;
  const audioMode = options.audioMode ?? "encode";
  const setsPicture = width !== undefined || height !== undefined || fps !== undefined;
  const setsSound = audioBitrate !== undefined || audioGainTenthsDb !== undefined;
  if (setsPicture && streams === "audioOnly") {
    return { failure: "videoOptionsUnavailable" };
  }
  if (
    // A copy keeps the bitrate and the level of the source (ADR 048, ADR 061).
    (setsSound && (streams === "videoOnly" || audioMode === "copy")) ||
    (audioBitrate !== undefined && isLosslessAudioEncoder(stored.audioEncoder))
  ) {
    return { failure: "audioOptionsUnavailable" };
  }
  if (
    audioMode === "copy" &&
    !canCopyAudio({
      probe: facts.copyProbe,
      container: stored.container,
      streams,
      segmentCount: facts.copySegmentCount,
    })
  ) {
    return { failure: "audioCopyUnavailable" };
  }
  if ((width === undefined) !== (height === undefined)) {
    return { failure: "invalidResolution" };
  }

  const preset: Preset = {
    ...stored,
    ...(width === undefined || height === undefined
      ? {}
      : { resolution: { w: width, h: height } }),
    ...(fps === undefined ? {} : { frameRate: { n: fps, d: 1 } }),
    ...(audioBitrate === undefined ? {} : { audioBitrate }),
    // The adjusted gain of a request belongs to a measurement of the setup step (ADR 061). No step
    // measured here, so the copy of the preset carries the gain.
    ...(audioGainTenthsDb === undefined ? {} : { audioGainTenthsDb }),
  };
  for (const { field } of validatePresetFields(preset)) {
    const failure = OVERRIDE_FAILURES[field];
    if (failure !== undefined) {
      return { failure };
    }
  }
  return { preset, streams, audioMode };
}

/** The scope of the export, or null when the client asks for a selection and nothing is selected. */
function scopeOf(options: McpExportOptions): ExportScope | null {
  if (options.scope !== "selected") {
    return WHOLE_EXPORT_SCOPE;
  }
  const timeline = timelineStore.getState();
  const ids = findSelectedSegments(
    timeline.segments,
    timeline.selectedSegmentIds,
    timeline.sourceId,
  ).map(({ segment }) => segment.id);
  return ids.length === 0 ? null : createSegmentListScope(timeline, ids);
}

/** The most that the progress shows while the run did not end. */
const MAX_LIVE_FRACTION = 0.99;

/**
 * The part of the encode that is done, or null when it is not known. The check of the audio has a
 * percent of its own before the encode (ADR 097), so it gives null. An export of audio only has no
 * frames to count (ADR 036).
 */
function liveFraction(state: ExportState): number | null {
  const view = presentExportProgress(state);
  const fraction = view?.percentFraction ?? null;
  return fraction === null || view?.basePhase === "preparing"
    ? null
    : Math.min(fraction, MAX_LIVE_FRACTION);
}

function failureOf(error: ExportError | null): string {
  return error?.code ?? "unknown";
}

/**
 * The end of the run `runId`, or null while it waits or runs. The export store holds the run from its
 * start, also after its end, until the next run or a reset takes its place. The queue holds the end
 * from then on.
 */
function endOfRun(
  runId: string,
  { exportStore: runs, queueStore }: McpExportDependencies,
): { readonly failure: string | null } | null {
  const queue = queueStore.getState();
  const ended = queue.ended.find((entry) => entry.runId === runId) ?? null;
  if (ended !== null) {
    return { failure: ended.status === "finished" ? null : failureOf(ended.error) };
  }
  const current = runs.getState();
  if (current.runId === runId) {
    if (isExportRunLive(current)) {
      return null;
    }
    return { failure: current.status === "finished" ? null : failureOf(current.error) };
  }
  // A cancel takes a waiting run out of the batch with no record (ADR 049). Every other run of the
  // batch waits, or is between the queue and the export store.
  return queue.order.includes(runId) ? null : { failure: "canceled" };
}

/** Follows the run to its end. A cancel of the task stops this run only. */
function followRun(
  runId: string,
  task: WorkflowTask,
  dependencies: McpExportDependencies,
): Promise<string | null> {
  const { exportStore: runs, queueStore } = dependencies;
  return new Promise((resolve) => {
    let settled = false;
    let shown = 0;
    const check = (): void => {
      if (settled) {
        return;
      }
      const end = endOfRun(runId, dependencies);
      if (end !== null) {
        settled = true;
        for (const stop of stops) {
          stop();
        }
        resolve(end.failure);
        return;
      }
      const state = runs.getState();
      const fraction = state.runId === runId ? liveFraction(state) : null;
      if (fraction !== null && fraction > shown) {
        shown = fraction;
        task.progress(fraction);
      }
    };
    /** Gives false when the run goes on, so the client can ask again. Null after the end of the run. */
    const cancel = (): Promise<boolean> | null => {
      if (settled) {
        return null;
      }
      // Both stores send the id of the run, and show the user that it stops.
      if (queueStore.getState().waiting.includes(runId)) {
        return queueStore.getState().remove(runId);
      }
      if (runs.getState().runId === runId) {
        return runs.getState().cancelExport();
      }
      // The run is on its way from the queue to the export store, so nothing asked it to stop.
      return Promise.resolve(false);
    };
    const stops = [runs.subscribe(check), queueStore.subscribe(check)];
    check();
    // A cancel that came while the backend accepted the run had no run to stop. It runs `cancel` now.
    task.onCancel(cancel);
  });
}

/**
 * Waits until the page has the runs of the backend and the settings, or until a cancel of the task. After
 * a reload of the page, the stores show the runs only after the recovery.
 */
function waitForPage(
  { signal }: WorkflowTask,
  { loadSettings }: McpExportDependencies,
): Promise<void> {
  const canceled = new Promise<void>((resolve) => {
    signal.addEventListener(
      "abort",
      () => {
        resolve();
      },
      { once: true },
    );
  });
  const ready = async (): Promise<void> => {
    await exportRecoveryGate.pending();
    await loadSettings();
  };
  return Promise.race([canceled, ready()]);
}

async function startAndFollow(
  options: McpExportOptions,
  task: WorkflowTask,
  dependencies: McpExportDependencies,
): Promise<string | null> {
  // The selection is not a part of the revision of the project, so `task.current` does not see a change
  // of it. The export takes the selection of the request, before the first wait. The flow tests later
  // that the segments of this scope did not change.
  const scope = scopeOf(options);
  if (scope === null) {
    return "noSegments";
  }

  const { exportStore: runs, queueStore, scopeStore } = dependencies;
  /** The reason to start nothing now, or null. Each wait before the start asks again after it. */
  const refusal = (): string | null => {
    if (task.signal.aborted) {
      return "canceled";
    }
    if (!task.current()) {
      return "staleProject";
    }
    return dependencies.isUserSettingUp() ? "busy" : null;
  };

  await waitForPage(task, dependencies);
  const early = refusal();
  if (early !== null) {
    return early;
  }
  const settings = dependencies.getSettings();
  if (settings === null) {
    return "settingsUnavailable";
  }

  const outcome: { runId: string | null; failure: string | null } = {
    runId: null,
    failure: null,
  };
  let runSettings = settings;
  const controller = createExportFlowController({
    // No dialog shows, so the target of the flow is always idle and nothing needs a label.
    setModalOpen: () => {},
    filterName: "",
    audioFilterName: "",
    getExportState: () => ({ status: "idle", tracking: false }),
    getError: () => null,
    getStartFailure: () => null,
    reset: () => {},
    reportError: (error) => {
      outcome.failure = failureOf(normalizeExportError(error));
    },
    openSaveDialog: () => Promise.resolve(options.outputPath),
    readSourceRevision: dependencies.readSourceRevision,
    getSettings: () => runSettings,
    scope,
    // The setup scope of the dialog belongs to the user.
    scopeStore: createExportScopeStore({ shownRunIds: () => [] }),
    submit: async (request) => {
      const late = refusal();
      if (late !== null) {
        outcome.failure = late;
        return { kind: "superseded" };
      }
      const result = await queueStore
        .getState()
        .submit({ ...request, createOnly: true });
      switch (result.kind) {
        case "started":
        case "queued":
          outcome.runId = result.runId;
          scopeStore.getState().keepRun(result.runId, scope);
          break;
        case "failed": {
          const { error } = runs.getState();
          outcome.failure = failureOf(error);
          if (error !== null) {
            scopeStore.getState().keepFailure(error, scope);
          }
          break;
        }
        case "superseded":
          outcome.failure = "exportSuperseded";
          break;
        case "refused":
          // The flow reports the error of the result.
          break;
      }
      return result;
    },
  });

  const checked = await controller.run();
  const late = refusal();
  if (late !== null) {
    return late;
  }
  if (!checked) {
    return outcome.failure ?? "unknown";
  }
  const plan = planExport(options, settings, scope);
  if ("failure" in plan) {
    return plan.failure;
  }
  // The flow finds the preset by its id in the settings. With this preset as the active one, it saves
  // no settings after the start.
  runSettings = { ...settings, presets: [plan.preset], activePresetId: plan.preset.id };
  await controller.confirm(plan.preset.id, plan.streams, plan.audioMode);
  if (outcome.runId !== null) {
    return followRun(outcome.runId, task, dependencies);
  }
  return task.signal.aborted ? "canceled" : (outcome.failure ?? "staleProject");
}

/**
 * Exports the project to the new file of `options` and follows the run to its end. Gives null after a
 * success, and else a stable code with no path and no message.
 *
 * Before the start, a change of the project or a cancel of the task ends it with no export. The request
 * holds everything that the run reads, so a later edit does not change or stop the run.
 */
export async function runMcpExport(
  options: McpExportOptions,
  task: WorkflowTask,
  dependencies: Partial<McpExportDependencies> = {},
): Promise<string | null> {
  try {
    return await startAndFollow(options, task, { ...PRODUCTION, ...dependencies });
  } catch (error) {
    // The message of an error can hold a path.
    return task.signal.aborted ? "canceled" : failureOf(normalizeExportError(error));
  }
}
