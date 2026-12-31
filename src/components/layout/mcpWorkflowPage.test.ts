import { beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkflowTask } from "@/features/mcpProject/workflow";
import { mcpWorkflowRunners } from "./mcpWorkflowPage";

const page = vi.hoisted(() => ({
  isMcpActionBlocked: vi.fn(() => false),
  importMcpMedia: vi.fn(() => Promise.resolve("import")),
  openMcpProject: vi.fn(() => Promise.resolve("open")),
  saveMcpProject: vi.fn(() => Promise.resolve("save")),
  runMcpTranscription: vi.fn(() => Promise.resolve("transcription")),
  runMcpExport: vi.fn(() => Promise.resolve("export")),
  listMcpExportPresets: vi.fn(() =>
    Promise.resolve({ activePresetId: "preset", presets: [] }),
  ),
}));

vi.mock("./mcpActionsPage", () => ({ isMcpActionBlocked: page.isMcpActionBlocked }));
vi.mock("./mcpFiles", () => ({
  importMcpMedia: page.importMcpMedia,
  openMcpProject: page.openMcpProject,
  saveMcpProject: page.saveMcpProject,
}));
vi.mock("./mcpTranscription", () => ({
  runMcpTranscription: page.runMcpTranscription,
}));
vi.mock("./mcpExport", () => ({
  listMcpExportPresets: page.listMcpExportPresets,
  runMcpExport: page.runMcpExport,
}));

const task: WorkflowTask = {
  current: () => true,
  progress: () => {},
  onCancel: () => {},
  signal: new AbortController().signal,
  keepProject: () => false,
};

describe("mcpWorkflowRunners", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("gives each job its arguments and its task, and gives its end back", async () => {
    const { exportProject, importMedia, openProject, saveProject, transcribe } =
      mcpWorkflowRunners;
    expect(await importMedia("/in/a.mp4", task)).toBe("import");
    expect(page.importMcpMedia).toHaveBeenCalledExactlyOnceWith("/in/a.mp4", task);

    // The folder limits the files that the project can use, so it must not change places.
    expect(await openProject("/in/a.qcproj", "/in", task)).toBe("open");
    expect(page.openMcpProject).toHaveBeenCalledExactlyOnceWith(
      "/in/a.qcproj",
      "/in",
      task,
    );

    expect(await saveProject("/out/b.qcproj", task)).toBe("save");
    expect(page.saveMcpProject).toHaveBeenCalledExactlyOnceWith("/out/b.qcproj", task);

    expect(await transcribe("c1", task)).toBe("transcription");
    expect(page.runMcpTranscription).toHaveBeenCalledExactlyOnceWith("c1", task);

    const options = { outputPath: "/out/c.mp4", scope: "all" } as const;
    expect(await exportProject(options, task)).toBe("export");
    expect(page.runMcpExport).toHaveBeenCalledExactlyOnceWith(options, task);
  });

  it("starts jobs under the conditions of the actions, and lists the presets", async () => {
    expect(mcpWorkflowRunners.isBlocked()).toBe(false);
    page.isMcpActionBlocked.mockReturnValueOnce(true);
    expect(mcpWorkflowRunners.isBlocked()).toBe(true);
    expect(await mcpWorkflowRunners.listExportPresets()).toEqual({
      activePresetId: "preset",
      presets: [],
    });
    // The list reads the settings of the page, and takes nothing from the client.
    expect(page.listMcpExportPresets).toHaveBeenCalledExactlyOnceWith();
  });
});
