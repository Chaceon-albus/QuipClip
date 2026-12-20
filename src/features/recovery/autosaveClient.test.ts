import { describe, expect, it, vi } from "vitest";
import { BACKEND_COMMANDS } from "@/lib/ipc";
import type { PersistedSource, Project } from "@/types/project";
import {
  findProjectAutosave,
  listAutosaves,
  matchSourceAutosaves,
  readAutosave,
  removeAutosave,
  writeAutosave,
} from "./autosaveClient";
import { AutosaveCommandError } from "./autosaveTypes";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const ID = "0123456789abcdef";
const REVISION = "b".repeat(64);
const FILE = "/x/cut.qcproj";

function sourceWithRelPath(): PersistedSource {
  return {
    id: "s1",
    path: "/x/clips/a.mp4",
    relPath: "clips/a.mp4",
    size: 10,
    mtime: 1,
    videoStreamIndex: 0,
    videoTimeBase: { n: 1, d: 1000 },
    videoStartPts: null,
    videoEndPts: null,
    videoDurationTicks: null,
    approximateDurationSeconds: null,
    avgFrameRate: null,
    rFrameRate: null,
    reportedFrameCount: null,
  };
}

function createProject(sources: PersistedSource[] = []): Project {
  return { schemaVersion: 1, sources, clips: [], segments: [] };
}

function summary(overrides: Record<string, unknown> = {}) {
  return {
    id: ID,
    writtenAtMs: 5,
    file: FILE,
    fileRevision: REVISION,
    proposedPath: null,
    saved: true,
    segmentCount: 2,
    sourcePaths: ["/x/clips/a.mp4"],
    ...overrides,
  };
}

describe("autosave clients", () => {
  it("names the six commands as the Rust registration does", () => {
    expect(BACKEND_COMMANDS.LIST_AUTOSAVES).toBe("list_autosaves");
    expect(BACKEND_COMMANDS.WRITE_AUTOSAVE).toBe("write_autosave");
    expect(BACKEND_COMMANDS.REMOVE_AUTOSAVE).toBe("remove_autosave");
    expect(BACKEND_COMMANDS.READ_AUTOSAVE).toBe("read_autosave");
    expect(BACKEND_COMMANDS.MATCH_SOURCE_AUTOSAVES).toBe("match_source_autosaves");
    expect(BACKEND_COMMANDS.FIND_PROJECT_AUTOSAVE).toBe("find_project_autosave");
  });

  it("writes the work with its id, the number to keep, and no relPath", async () => {
    const invoke = vi
      .fn()
      .mockResolvedValue({ owner: true, status: "done", current: "written" });
    const project = createProject([sourceWithRelPath()]);
    const result = await writeAutosave(
      "7",
      ID,
      20,
      { file: FILE, fileRevision: REVISION, proposedPath: null, saved: false, project },
      { invoke },
    );
    expect(result).toEqual({ owner: true, status: "done", current: "written" });
    expect(invoke).toHaveBeenCalledTimes(1);
    const [command, args] = invoke.mock.calls[0] as [string, Record<string, unknown>];
    expect(command).toBe("write_autosave");
    expect(Object.keys(args).sort()).toEqual(["id", "keep", "token", "work"]);
    expect(args.token).toBe("7");
    expect(args.id).toBe(ID);
    expect(args.keep).toBe(20);
    const work = args.work as Record<string, unknown>;
    expect(Object.keys(work).sort()).toEqual([
      "file",
      "fileRevision",
      "project",
      "proposedPath",
      "saved",
    ]);
    expect(work).toMatchObject({
      file: FILE,
      fileRevision: REVISION,
      proposedPath: null,
      saved: false,
    });
    const sent = work.project as Project;
    expect("relPath" in sent.sources[0]).toBe(false);
    // The document of the page is not changed.
    expect(project.sources[0].relPath).toBe("clips/a.mp4");
  });

  it("removes an entry with the token and the id", async () => {
    const invoke = vi
      .fn()
      .mockResolvedValue({ owner: true, status: "done", current: "nothing" });
    await expect(removeAutosave("7", ID, { invoke })).resolves.toEqual({
      owner: true,
      status: "done",
      current: "nothing",
    });
    expect(invoke).toHaveBeenCalledWith("remove_autosave", { token: "7", id: ID });
  });

  it("answers a failure with no owner for a rejection and for an answer of the wrong shape", async () => {
    for (const invoke of [
      vi.fn().mockRejectedValue("ipc down"),
      vi.fn().mockResolvedValue({ owner: true, status: "done", current: "nothing" }),
    ]) {
      const result = await writeAutosave(
        "7",
        ID,
        20,
        {
          file: null,
          fileRevision: null,
          proposedPath: null,
          saved: false,
          project: createProject(),
        },
        { invoke },
      );
      expect(result).toMatchObject({
        owner: false,
        status: "failed",
        current: "notKnown",
      });
      expect(result.error).toBeInstanceOf(AutosaveCommandError);
      expect(result.error?.code).toBe("unknown");
    }
    const removed = await removeAutosave("7", ID, {
      invoke: vi
        .fn()
        .mockResolvedValue({ owner: true, status: "done", current: "written" }),
    });
    expect(removed).toMatchObject({
      owner: false,
      status: "failed",
      current: "notKnown",
    });
  });

  it("lists the entries with the token", async () => {
    const answer = {
      owner: true,
      status: "done",
      complete: true,
      entries: [summary()],
    };
    const invoke = vi.fn().mockResolvedValue(answer);
    await expect(listAutosaves("7", { invoke })).resolves.toEqual(answer);
    expect(invoke).toHaveBeenCalledWith("list_autosaves", { token: "7" });
    await expect(
      listAutosaves("7", { invoke: vi.fn().mockRejectedValue(new Error("x")) }),
    ).resolves.toMatchObject({
      owner: false,
      status: "failed",
      complete: false,
      entries: [],
    });
  });

  it("reads an entry, and refuses the answer of another entry", async () => {
    const { relPath: _relPath, ...plain } = sourceWithRelPath();
    const entry = {
      summary: summary({ segmentCount: 0 }),
      project: createProject([plain]),
      candidates: [["/x/clips/a.mp4"]],
    };
    const invoke = vi.fn().mockResolvedValue({ owner: true, status: "done", entry });
    const read = await readAutosave("7", ID, { invoke });
    expect(read.status).toBe("done");
    expect(read.entry?.summary.id).toBe(ID);
    expect(invoke).toHaveBeenCalledWith("read_autosave", { token: "7", id: ID });
    const other = await readAutosave("7", "fedcba9876543210", { invoke });
    expect(other).toMatchObject({ owner: false, status: "failed" });
    expect(other.error?.code).toBe("unknown");
  });

  it("finds the entries of a project file", async () => {
    const answer = { owner: true, status: "done", entries: [summary()] };
    const invoke = vi.fn().mockResolvedValue(answer);
    await expect(findProjectAutosave("7", FILE, { invoke })).resolves.toEqual(answer);
    expect(invoke).toHaveBeenCalledWith("find_project_autosave", {
      token: "7",
      file: FILE,
    });
    // An entry of another file is an answer of the wrong shape.
    await expect(
      findProjectAutosave("7", "/y/other.qcproj", { invoke }),
    ).resolves.toMatchObject({ owner: false, status: "failed", entries: [] });
  });

  it("matches the sources of an import with their facts, and a fingerprint only when kept", async () => {
    const answer = {
      owner: true,
      status: "done",
      entries: [{ summary: summary(), fileHolds: true }],
    };
    const invoke = vi.fn().mockResolvedValue(answer);
    const result = await matchSourceAutosaves(
      "7",
      [
        { path: "/x/clips/a.mp4", size: 10, mtime: 1 },
        {
          path: "/x/live.flv",
          size: 2000,
          mtime: 3,
          fingerprint: { start: "0", fnv1a64: "0123456789abcdef" },
        },
      ],
      { invoke },
    );
    expect(result).toEqual(answer);
    expect(invoke).toHaveBeenCalledWith("match_source_autosaves", {
      token: "7",
      sources: [
        { path: "/x/clips/a.mp4", size: 10, mtime: 1 },
        {
          path: "/x/live.flv",
          size: 2000,
          mtime: 3,
          fingerprint: { start: "0", fnv1a64: "0123456789abcdef" },
        },
      ],
    });
    const sent = (invoke.mock.calls[0] as [string, { sources: object[] }])[1]
      .sources[0];
    expect("fingerprint" in sent).toBe(false);
  });
});
