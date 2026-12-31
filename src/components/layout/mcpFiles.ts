/**
 * The file operations of an MCP client in the main window (ADR 121): the import of one file, the open of
 * a project file, and the save of the project to a new file.
 *
 * Rust checked each path before the request came here. The operations use the import line, the open step
 * and the save step of the page, with their guards. No user answers for the client, so an operation asks
 * nothing. It stops with a code when the user would have to decide, and its failure shows no error in the
 * editor.
 *
 * Each operation resolves with null after a success, or with a code that holds no path and no message.
 */

import {
  recognizeSpeechDialogStore,
  runningRecognitionJob,
} from "@/components/speech/recognizeSpeechDialogController";
import type { WorkflowTask } from "@/features/mcpProject/workflow";
import { loadProject } from "@/features/project/client";
import type { OpenProjectError, OpenProjectResult } from "@/features/project/openStep";
import { directoryOfPath, hasProjectExtension } from "@/features/project/paths";
import { projectSaveStep } from "@/features/project/saveAction";
import type { ProjectSaveError, ProjectSaveStep } from "@/features/project/saveStep";
import type { LoadProjectResult } from "@/features/project/types";
import { importClips } from "@/features/sequence/importClips";
import { isExportOpenStepWaiting } from "./exportFlowController";
import { isMcpActionBlocked } from "./mcpActionsPage";
import { pointerSeekHold } from "./pointerSeekHold";
import { quitGuard, type QuitGuard } from "./quitGuardController";

export interface McpFilesDependencies {
  /** True while the user or another task of the page holds the editor. No operation starts then. */
  readonly isBusy: () => boolean;
  /**
   * True while the open of a project would cancel other work. The open tests it again in its turn, when
   * its own flow holds the quit guard, so `isBusy` cannot tell.
   */
  readonly blocksOpen: () => boolean;
  readonly guard: Pick<QuitGuard, "canOpen" | "requestOpenProject"> & {
    readonly openStep: Pick<QuitGuard["openStep"], "cancel">;
  };
  readonly importClips: typeof importClips;
  readonly saveStep: Pick<ProjectSaveStep, "saveNew">;
  /** Reads a project file, with the candidates of its sources only in `inputRoot`. */
  readonly loadProject: (path: string, inputRoot: string) => Promise<LoadProjectResult>;
}

export interface McpFiles {
  /** Imports the file at `path` as a clip at the end of the sequence. */
  readonly importMcpMedia: (path: string, task: WorkflowTask) => Promise<string | null>;
  /**
   * Opens the project file at `path` in place of the project, when that loses no work and each source is
   * in `inputRoot`.
   */
  readonly openMcpProject: (
    path: string,
    inputRoot: string,
    task: WorkflowTask,
  ) => Promise<string | null>;
  /** Saves the project to a new file at `path`, as Save As does. */
  readonly saveMcpProject: (path: string, task: WorkflowTask) => Promise<string | null>;
}

/** The code of a command, or `fallback` for the code that says nothing. */
function codeOr(code: string, fallback: string): string {
  return code === "unknown" ? fallback : code;
}

/** Why `task` cannot change the project any more, or null. */
function obstacleOf(task: WorkflowTask): string | null {
  if (task.signal.aborted) {
    return "canceled";
  }
  return task.current() ? null : "staleProject";
}

function openErrorCodeOf(error: OpenProjectError): string {
  switch (error.kind) {
    case "loadFailed":
      return codeOr(error.error.code, "openFailed");
    case "documentRefused":
    case "entriesDiffer":
    case "sequenceRefused":
      return "invalidProject";
    case "autosaveReadFailed":
      return "openFailed";
  }
}

function openCodeOf(result: OpenProjectResult, task: WorkflowTask): string | null {
  switch (result.status) {
    case "opened":
      return null;
    case "canceled":
      return "canceled";
    case "stale":
      return obstacleOf(task) ?? "staleProject";
    case "blocked":
      return "busy";
    case "refused":
      return result.reason;
    case "failed":
      return openErrorCodeOf(result.error);
    case "restored":
    case "stopped":
      // Only an open of the user restores an entry or shows the save prompt.
      return "openFailed";
  }
}

function saveErrorCodeOf(error: ProjectSaveError): string {
  switch (error.kind) {
    case "noClip":
      return "emptyProject";
    case "invalidName":
      return "invalidProjectName";
    case "missingSource":
      return "sourceMissing";
    case "documentRefused":
      return error.problem.kind === "clipExtentUnknown"
        ? "sourceExtentUnknown"
        : "invalidProject";
    case "writeFailed":
      return codeOr(error.error.code, "saveFailed");
    case "dialogFailed":
      return "saveFailed";
  }
}

/** Creates the file operations over `dependencies`. */
export function createMcpFiles({
  isBusy,
  blocksOpen,
  guard,
  importClips: runImport,
  saveStep,
  loadProject: readProject,
}: McpFilesDependencies): McpFiles {
  const startObstacleOf = (task: WorkflowTask): string | null =>
    obstacleOf(task) ?? (isBusy() ? "busy" : null);

  return {
    importMcpMedia: async (path, task) => {
      const obstacle = startObstacleOf(task);
      if (obstacle !== null) {
        return obstacle;
      }
      if (hasProjectExtension(path)) {
        return "unsupportedFile";
      }
      // Rust gave the canonical path of a file in the input folder. Its directory is the limit of the
      // import, so a link that takes the place of the file or of a folder above it leads nowhere.
      const inputRoot = directoryOfPath(path);
      if (inputRoot === null) {
        return "invalidPath";
      }
      const failure: { code: string | null } = { code: null };
      // The probe of a file cannot stop. After a cancel it ends alone, and its clip does not join.
      const end: { code: string | null } = { code: "canceled" };
      const canceled = new Promise<void>((resolve) => {
        task.signal.addEventListener("abort", () => resolve(), { once: true });
      });
      const running = runImport([path], null, {
        client: {
          inputRoot,
          admits: () => {
            // A quit, an open or Clear Timeline can start while the file imports.
            failure.code ??= obstacleOf(task) ?? (guard.canOpen() ? null : "busy");
            return failure.code === null;
          },
          onFailure: (error) => {
            failure.code ??= codeOr(error.code, "importFailed");
          },
        },
        // The report comes in the same step as the insertion of the clip, so a cancel after it does not
        // hide the change.
        onReport: ({ added }) => {
          end.code = added.length > 0 ? null : (failure.code ?? "importFailed");
        },
      });
      try {
        await Promise.race([running, canceled]);
      } catch {
        return "importFailed";
      }
      return end.code;
    },

    openMcpProject: async (path, inputRoot, task) => {
      const obstacle = startObstacleOf(task);
      if (obstacle !== null) {
        return obstacle;
      }
      if (!hasProjectExtension(path)) {
        return "invalidProjectName";
      }
      // The guard runs one open at a time, so until the end of this one, `cancel` stops no other open.
      const cancel = () => {
        guard.openStep.cancel();
      };
      task.signal.addEventListener("abort", cancel, { once: true });
      try {
        const result = await guard.requestOpenProject(path, {
          holds: () => obstacleOf(task) === null,
          client: {
            inputRoot,
            loadProject: (file) => readProject(file, inputRoot),
            isBusy: blocksOpen,
            commit: (change) => task.keepProject(change),
          },
        });
        return openCodeOf(result, task);
      } catch {
        return "openFailed";
      } finally {
        task.signal.removeEventListener("abort", cancel);
      }
    },

    saveMcpProject: async (path, task) => {
      const obstacle = startObstacleOf(task);
      if (obstacle !== null) {
        return obstacle;
      }
      // The step reads the project in this call. A write that started does not stop, so a later cancel
      // changes nothing, and the client gets the result of the write.
      try {
        const result = await saveStep.saveNew(path);
        switch (result.status) {
          case "saved":
            return null;
          case "failed":
            return saveErrorCodeOf(result.error);
          default:
            return result.status;
        }
      } catch {
        return "saveFailed";
      }
    },
  };
}

/** The file operations over the page of the main window. */
export const { importMcpMedia, openMcpProject, saveMcpProject }: McpFiles =
  createMcpFiles({
    isBusy: () => isMcpActionBlocked() || isExportOpenStepWaiting(),
    blocksOpen: () =>
      isExportOpenStepWaiting() ||
      pointerSeekHold.isHeld() ||
      // The open removes the results of the project, and with them the recognition that runs.
      runningRecognitionJob(recognizeSpeechDialogStore.getState()) !== null,
    guard: quitGuard,
    importClips,
    saveStep: projectSaveStep,
    loadProject: (path, inputRoot) => loadProject(path, { inputRoot }),
  });
