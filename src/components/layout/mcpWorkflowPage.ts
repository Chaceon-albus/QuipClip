/**
 * The jobs of the MCP tools over the page of the main window (ADR 121): the files, the recognition and the
 * export. The bridge tests each request and keeps the jobs (`workflow.ts`).
 */

import type { McpWorkflowRunners } from "@/features/mcpProject/workflow";
import { isMcpActionBlocked } from "./mcpActionsPage";
import { listMcpExportPresets, runMcpExport } from "./mcpExport";
import { importMcpMedia, openMcpProject, saveMcpProject } from "./mcpFiles";
import { runMcpTranscription } from "./mcpTranscription";

export const mcpWorkflowRunners: McpWorkflowRunners = {
  // A job starts under the conditions of an action. A job that runs can hold the editor itself, and a
  // client can still read or cancel it then.
  isBlocked: isMcpActionBlocked,
  listExportPresets: () => listMcpExportPresets(),
  importMedia: (path, task) => importMcpMedia(path, task),
  openProject: (path, inputRoot, task) => openMcpProject(path, inputRoot, task),
  saveProject: (path, task) => saveMcpProject(path, task),
  transcribe: (clipId, task) => runMcpTranscription(clipId, task),
  exportProject: (options, task) => runMcpExport(options, task),
};
