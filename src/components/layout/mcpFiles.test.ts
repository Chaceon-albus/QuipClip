import { describe, expect, it, vi } from "vitest";
import { createMediaStore } from "@/features/media/store";
import { ImportMediaError, type ImportMediaResult } from "@/features/media/types";
import type { WorkflowTask } from "@/features/mcpProject/workflow";
import type {
  OpenProjectOptions,
  OpenProjectResult,
} from "@/features/project/openStep";
import { flush, held, mediaAt, type Held } from "@/features/project/projectTestSupport";
import type { ProjectSaveResult } from "@/features/project/saveStep";
import { ProjectCommandError, type LoadProjectResult } from "@/features/project/types";
import { importClips } from "@/features/sequence/importClips";
import { createTimelineStore } from "@/features/timeline/store";
import { createMcpFiles } from "./mcpFiles";

const PROJECT = "/in/cut.qcproj";

function harness(
  files: Record<string, ImportMediaResult | Held<ImportMediaResult>> = {},
) {
  const facts = { busy: false, blocksOpen: false, canOpen: true, current: true };
  const readMedia = vi.fn((path: string, _inputRoot?: string) => {
    const file = files[path];
    if (file === undefined) {
      return Promise.reject(new ImportMediaError({ code: "pathNotFound" }));
    }
    return "promise" in file ? file.promise : Promise.resolve(file);
  });
  const media = createMediaStore({ importMedia: readMedia });
  const timeline = createTimelineStore();
  const opening = held<OpenProjectResult>();
  const requestOpenProject = vi.fn(
    (_path: string, _options?: OpenProjectOptions) => opening.promise,
  );
  const cancelOpen = vi.fn(() => {
    opening.resolve({ status: "canceled" });
  });
  const saveNew = vi.fn((path: string): Promise<ProjectSaveResult> =>
    Promise.resolve({ status: "saved", path, bound: true }),
  );
  const loadProject = vi.fn((_path: string, _inputRoot: string) =>
    Promise.reject<LoadProjectResult>(new Error("not used")),
  );
  const operations = createMcpFiles({
    isBusy: () => facts.busy,
    blocksOpen: () => facts.blocksOpen,
    guard: {
      canOpen: () => facts.canOpen,
      requestOpenProject,
      openStep: { cancel: cancelOpen },
    },
    importClips: (paths, index, dependencies) =>
      importClips(paths, index, { ...dependencies, media, timeline }),
    saveStep: { saveNew },
    loadProject,
  });
  const abort = new AbortController();
  const keepProject = vi.fn((commit: () => void) => {
    if (facts.current) {
      commit();
    }
    return facts.current;
  });
  const task: WorkflowTask = {
    current: () => facts.current,
    progress: vi.fn(),
    onCancel: vi.fn(),
    signal: abort.signal,
    keepProject,
  };
  return {
    abort,
    cancelOpen,
    facts,
    keepProject,
    loadProject,
    media,
    opening,
    readMedia,
    requestOpenProject,
    saveNew,
    task,
    timeline,
    importMedia: (path: string) => operations.importMcpMedia(path, task),
    open: (path = PROJECT) => operations.openMcpProject(path, "/in", task),
    save: (path = "/out/new.qcproj") => operations.saveMcpProject(path, task),
    paths: () =>
      timeline
        .getState()
        .clips.map(({ sourceId }) => media.getState().sources[sourceId]?.path),
  };
}

describe("the start of a file operation of a client", () => {
  it("refuses a busy editor, another project and a canceled job", async () => {
    const cases: [(h: ReturnType<typeof harness>) => void, string][] = [
      [(h) => (h.facts.busy = true), "busy"],
      [(h) => (h.facts.current = false), "staleProject"],
      [(h) => h.abort.abort(), "canceled"],
    ];
    for (const [change, code] of cases) {
      const h = harness({ "/in/a.mp4": mediaAt("/in/a.mp4") });
      change(h);
      expect(await h.importMedia("/in/a.mp4")).toBe(code);
      expect(await h.open()).toBe(code);
      expect(await h.save()).toBe(code);
      expect(h.paths()).toEqual([]);
      expect(h.requestOpenProject).not.toHaveBeenCalled();
      expect(h.saveNew).not.toHaveBeenCalled();
    }
  });
});

describe("importMcpMedia", () => {
  it("adds a video or an audio file at the end, and keeps the kind of the project", async () => {
    const audio = (path: string) => mediaAt(path, {}, { audioOnly: true });
    const h = harness({
      "/in/a.mp4": mediaAt("/in/a.mp4"),
      "/in/b.mp4": mediaAt("/in/b.mp4"),
      "/in/a.m4a": audio("/in/a.m4a"),
    });
    expect(await h.importMedia("/in/a.mp4")).toBeNull();
    expect(await h.importMedia("/in/b.mp4")).toBeNull();
    expect(await h.importMedia("/in/a.m4a")).toBe("audioNextToVideo");
    expect(h.paths()).toEqual(["/in/a.mp4", "/in/b.mp4"]);
    expect(h.media.getState().error).toBeNull();

    const sound = harness({ "/in/a.m4a": audio("/in/a.m4a") });
    expect(await sound.importMedia("/in/a.m4a")).toBeNull();
    expect(sound.paths()).toEqual(["/in/a.m4a"]);
  });

  it("limits the import to the directory of the file, and a root keeps its separator", async () => {
    for (const [path, inputRoot] of [
      ["/in/sub/a.mp4", "/in/sub"],
      ["/a.mp4", "/"],
      ["C:\\a.mp4", "C:\\"],
      ["\\\\?\\C:\\a.mp4", "\\\\?\\C:\\"],
      ["\\\\?\\C:\\in\\a.mp4", "\\\\?\\C:\\in"],
    ] as const) {
      const h = harness({ [path]: mediaAt(path) });
      expect(await h.importMedia(path)).toBeNull();
      expect(h.readMedia.mock.calls).toEqual([[path, inputRoot]]);
    }
    const h = harness();
    expect(await h.importMedia("a.mp4")).toBe("invalidPath");
    expect(h.readMedia).not.toHaveBeenCalled();
  });

  it("gives the code of a file that does not import, and takes no project file", async () => {
    const h = harness();
    expect(await h.importMedia("/in/none.mp4")).toBe("pathNotFound");
    expect(await h.importMedia(PROJECT)).toBe("unsupportedFile");
    expect(h.paths()).toEqual([]);
  });

  it("does not change a project that changed, or that the guard holds, during the import", async () => {
    for (const [change, code] of [
      [{ current: false }, "staleProject"],
      [{ canOpen: false }, "busy"],
    ] as const) {
      const file = held<ImportMediaResult>();
      const h = harness({ "/in/a.mp4": file });
      const end = h.importMedia("/in/a.mp4");
      await flush();
      Object.assign(h.facts, change);
      file.resolve(mediaAt("/in/a.mp4"));
      expect(await end).toBe(code);
      expect(h.paths()).toEqual([]);
      expect(h.media.getState()).toMatchObject({ sources: {}, error: null });
    }
  });

  it("ends at a cancel, and the clip of the late answer does not join", async () => {
    const file = held<ImportMediaResult>();
    const h = harness({ "/in/a.mp4": file });
    const end = h.importMedia("/in/a.mp4");
    await flush();
    h.abort.abort();
    expect(await end).toBe("canceled");
    file.resolve(mediaAt("/in/a.mp4"));
    await flush();
    expect(h.paths()).toEqual([]);
    expect(h.media.getState()).toMatchObject({ sources: {}, error: null });
  });
});

describe("openMcpProject", () => {
  it("opens through the guard, with the input folder and the commit of the job", async () => {
    const h = harness();
    const end = h.open();
    expect(h.requestOpenProject.mock.calls[0]?.[0]).toBe(PROJECT);
    const options = h.requestOpenProject.mock.calls[0]?.[1];
    const client = options?.client;
    if (client === undefined) {
      throw new Error("expected an open for a client");
    }

    await client.loadProject(PROJECT).catch(() => undefined);
    expect(h.loadProject).toHaveBeenCalledWith(PROJECT, "/in");
    expect(client.inputRoot).toBe("/in");
    expect(client.isBusy()).toBe(false);
    h.facts.blocksOpen = true;
    expect(client.isBusy()).toBe(true);

    const change = vi.fn();
    expect(options?.holds?.()).toBe(true);
    expect(client.commit(change)).toBe(true);
    h.facts.current = false;
    expect(options?.holds?.()).toBe(false);
    expect(client.commit(change)).toBe(false);
    expect(change).toHaveBeenCalledOnce();
    expect(h.keepProject).toHaveBeenCalledTimes(2);

    h.opening.resolve({ status: "opened", path: PROJECT });
    expect(await end).toBeNull();
  });

  it("gives a code with no path for each open that did not happen", async () => {
    const loadFailed = (code: "invalidJson" | "unknown"): OpenProjectResult => ({
      status: "failed",
      error: {
        kind: "loadFailed",
        error: new ProjectCommandError({ code, detail: "/in/secret" }),
      },
    });
    const cases: [OpenProjectResult, string][] = [
      [{ status: "blocked" }, "busy"],
      [{ status: "stale" }, "staleProject"],
      [{ status: "canceled" }, "canceled"],
      [{ status: "refused", reason: "unsavedChanges" }, "unsavedChanges"],
      [{ status: "refused", reason: "sourceMissing" }, "sourceMissing"],
      [loadFailed("invalidJson"), "invalidJson"],
      [loadFailed("unknown"), "openFailed"],
      [
        { status: "failed", error: { kind: "entriesDiffer", entryIds: ["a", "b"] } },
        "invalidProject",
      ],
    ];
    for (const [result, code] of cases) {
      const h = harness();
      h.opening.resolve(result);
      expect(await h.open()).toBe(code);
    }
    const thrown = harness();
    thrown.opening.reject(new Error("/in/secret"));
    expect(await thrown.open()).toBe("openFailed");
    expect(await harness().open("/in/a.mp4")).toBe("invalidProjectName");
  });

  it("cancels its own open, and no later open of the user", async () => {
    const h = harness();
    const end = h.open();
    h.abort.abort();
    expect(await end).toBe("canceled");
    expect(h.cancelOpen).toHaveBeenCalledOnce();

    const done = harness();
    done.opening.resolve({ status: "opened", path: PROJECT });
    expect(await done.open()).toBeNull();
    done.abort.abort();
    expect(done.cancelOpen).not.toHaveBeenCalled();
  });
});

describe("saveMcpProject", () => {
  it("saves to the new file, and gives a code for each failure", async () => {
    const h = harness();
    expect(await h.save()).toBeNull();
    expect(h.saveNew).toHaveBeenCalledWith("/out/new.qcproj");

    const writeFailed = (code: "permissionDenied" | "unknown"): ProjectSaveResult => ({
      status: "failed",
      error: { kind: "writeFailed", error: new ProjectCommandError({ code }) },
    });
    const cases: [ProjectSaveResult, string][] = [
      [{ status: "busy" }, "busy"],
      [{ status: "failed", error: { kind: "noClip" } }, "emptyProject"],
      [writeFailed("permissionDenied"), "permissionDenied"],
      [writeFailed("unknown"), "saveFailed"],
    ];
    for (const [result, code] of cases) {
      h.saveNew.mockResolvedValueOnce(result);
      expect(await h.save()).toBe(code);
    }
  });

  it("gives the result of a write that a cancel cannot stop", async () => {
    const h = harness();
    const write = held<ProjectSaveResult>();
    h.saveNew.mockReturnValueOnce(write.promise);
    const end = h.save();
    h.abort.abort();
    write.resolve({ status: "saved", path: "/out/new.qcproj", bound: true });
    expect(await end).toBeNull();
  });
});
