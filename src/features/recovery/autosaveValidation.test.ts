import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { ProjectCommandError } from "@/features/project/types";
import {
  AUTOSAVE_ERROR_CODES,
  AutosaveCommandError,
  BACKEND_AUTOSAVE_ERROR_CODES,
} from "./autosaveTypes";
import {
  isAutosaveEntryId,
  isProjectFileRevision,
  normalizeAutosaveCommandError,
  validateAutosaveChangeResult,
  validateAutosaveFindResult,
  validateAutosaveListResult,
  validateAutosaveMatchResult,
  validateAutosaveReadResult,
} from "./autosaveValidation";

const ID = "0123456789abcdef";
const OTHER_ID = "fedcba9876543210";
const REVISION = "a".repeat(64);
const FILE = "/Users/me/Cuts/Stream.qcproj";

function source(path: string, id = "s1") {
  return {
    id,
    path,
    size: 100,
    mtime: 1_700_000_000,
    videoStreamIndex: 0,
    videoTimeBase: { n: 1, d: 90_000 },
    videoStartPts: "0",
    videoEndPts: "900000",
    videoDurationTicks: "900000",
    approximateDurationSeconds: 10,
    avgFrameRate: { n: 30, d: 1 },
    rFrameRate: { n: 30, d: 1 },
    reportedFrameCount: "300",
  };
}

function document(sources = [source("/clips/a.mp4")]) {
  return {
    schemaVersion: 1,
    sources,
    clips: [{ id: "c1", sourceId: "s1" }],
    segments: [
      { id: "g1", inClipId: "c1", inPts: "10", outClipId: "c1", outPts: "20" },
    ],
  };
}

/** The summary of an entry as the backend answers it. */
function summary(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: ID,
    writtenAtMs: 1_787_000_000_000,
    file: FILE,
    fileRevision: REVISION,
    proposedPath: null,
    saved: false,
    segmentCount: 1,
    sourcePaths: ["/clips/a.mp4"],
    ...overrides,
  };
}

const REFUSED_ERROR = {
  code: "documentRefused",
  project: { code: "tooLarge" },
};

describe("the form of the identifiers", () => {
  it("knows an entry id and a revision of a project file", () => {
    expect(isAutosaveEntryId(ID)).toBe(true);
    for (const id of ["0123456789ABCDEF", "0123456789abcde", "../x", 5, null]) {
      expect(isAutosaveEntryId(id)).toBe(false);
    }
    expect(isProjectFileRevision(REVISION)).toBe(true);
    for (const revision of ["A".repeat(64), "a".repeat(63), "g".repeat(64), 1]) {
      expect(isProjectFileRevision(revision)).toBe(false);
    }
  });
});

describe("the change answer of write_autosave and remove_autosave", () => {
  it("validates each answer that the backend gives", () => {
    expect(
      validateAutosaveChangeResult(
        { owner: true, status: "done", current: "written" },
        "write",
      ),
    ).toEqual({ owner: true, status: "done", current: "written" });
    expect(
      validateAutosaveChangeResult(
        { owner: true, status: "done", current: "nothing" },
        "remove",
      ),
    ).toEqual({ owner: true, status: "done", current: "nothing" });
    for (const command of ["write", "remove"] as const) {
      expect(
        validateAutosaveChangeResult(
          { owner: false, status: "notOwner", current: "notKnown" },
          command,
        ),
      ).toEqual({ owner: false, status: "notOwner", current: "notKnown" });
      // A stale session can come with the owner bit set.
      expect(
        validateAutosaveChangeResult(
          { owner: true, status: "staleSession", current: "notKnown" },
          command,
        ).status,
      ).toBe("staleSession");
      // A command that did not run to its end does not know whether the process is the owner.
      expect(
        validateAutosaveChangeResult(
          {
            owner: false,
            status: "failed",
            current: "notKnown",
            error: { code: "commandExecutionFailed" },
          },
          command,
        ).error?.code,
      ).toBe("commandExecutionFailed");
    }
    const failedCodes = {
      write: ["invalidEntryId", "invalidKeepCount", "renameFailed", "writeFailed"],
      remove: ["invalidEntryId", "renameFailed", "removeFailed"],
    } as const;
    for (const command of ["write", "remove"] as const) {
      for (const code of failedCodes[command]) {
        const failed = validateAutosaveChangeResult(
          {
            owner: true,
            status: "failed",
            current: "notKnown",
            error: { code, detail: "os error 5" },
          },
          command,
        );
        expect(failed.error).toBeInstanceOf(AutosaveCommandError);
        expect(failed.error).toMatchObject({ code, detail: "os error 5" });
      }
    }
  });

  it("refuses a failure code that the command never answers, and a wrong owner bit", () => {
    const failed = (code: string, owner = true, project?: object) => ({
      owner,
      status: "failed",
      current: "notKnown",
      error: project === undefined ? { code } : { code, project },
    });
    const cases: [unknown, "write" | "remove"][] = [
      [failed("invalidKeepCount"), "remove"],
      [failed("writeFailed"), "remove"],
      [failed("removeFailed"), "write"],
      [failed("readFailed"), "write"],
      [failed("entryNotFound"), "remove"],
      [failed("invalidRecoveryFile"), "write"],
      [failed("unsupportedRecoveryVersion"), "write"],
      // Rust sends documentRefused only with refused.
      [failed("documentRefused", true, { code: "tooLarge" }), "write"],
      // Only commandExecutionFailed comes with no owner, and it never comes with the owner.
      [failed("writeFailed", false), "write"],
      [failed("commandExecutionFailed", true), "write"],
      [failed("commandExecutionFailed", true), "remove"],
    ];
    for (const [value, command] of cases) {
      expect(() => validateAutosaveChangeResult(value, command)).toThrow(TypeError);
    }
  });

  it("validates a refused document with its project error, and the entry not known", () => {
    const result = validateAutosaveChangeResult(
      { owner: true, status: "refused", current: "notKnown", error: REFUSED_ERROR },
      "write",
    );
    expect(result.status).toBe("refused");
    expect(result.error?.project).toBeInstanceOf(ProjectCommandError);
    expect(result.error?.project?.code).toBe("tooLarge");
  });

  it("refuses an answer that is not consistent or not of its shape", () => {
    const cases: [unknown, "write" | "remove"][] = [
      [null, "write"],
      [{ owner: true, status: "done" }, "write"],
      [{ owner: true, status: "done", current: "written", extra: 1 }, "write"],
      [{ owner: true, status: "done", current: "nothing" }, "write"],
      [{ owner: true, status: "done", current: "written" }, "remove"],
      [{ owner: true, status: "done", current: "notKnown" }, "write"],
      [{ owner: false, status: "done", current: "written" }, "write"],
      [{ owner: true, status: "notOwner", current: "notKnown" }, "write"],
      [{ owner: false, status: "notOwner", current: "nothing" }, "remove"],
      [{ owner: true, status: "staleSession", current: "written" }, "write"],
      [{ owner: true, status: "failed", current: "notKnown" }, "write"],
      [
        {
          owner: true,
          status: "failed",
          current: "written",
          error: { code: "writeFailed" },
        },
        "write",
      ],
      [
        {
          owner: true,
          status: "refused",
          current: "nothing",
          error: REFUSED_ERROR,
        },
        "write",
      ],
      [
        {
          owner: true,
          status: "refused",
          current: "notKnown",
          error: REFUSED_ERROR,
        },
        "remove",
      ],
      [
        {
          owner: true,
          status: "refused",
          current: "notKnown",
          error: { code: "writeFailed" },
        },
        "write",
      ],
      [
        {
          owner: true,
          status: "failed",
          current: "notKnown",
          error: { code: "notACode" },
        },
        "write",
      ],
      [
        {
          owner: true,
          status: "failed",
          current: "notKnown",
          error: { code: "writeFailed", project: { code: "tooLarge" } },
        },
        "write",
      ],
      [
        {
          owner: true,
          status: "done",
          current: "written",
          error: { code: "writeFailed" },
        },
        "write",
      ],
    ];
    for (const [value, command] of cases) {
      expect(() => validateAutosaveChangeResult(value, command)).toThrow(TypeError);
    }
  });
});

describe("the summary of an entry", () => {
  const list = (entries: unknown[]) => ({
    owner: true,
    status: "done",
    complete: true,
    entries,
  });

  it("copies each field of a valid summary", () => {
    const valid = [
      summary(),
      summary({
        id: OTHER_ID,
        file: null,
        fileRevision: null,
        proposedPath: "/p.qcproj",
      }),
      summary({
        id: "00000000000000aa",
        saved: true,
        segmentCount: 0,
        sourcePaths: [],
      }),
    ];
    const result = validateAutosaveListResult(list(valid));
    expect(result.entries).toEqual(valid);
    expect(result.entries[0]).not.toBe(valid[0]);
    expect(result.entries[0].sourcePaths).not.toBe(valid[0].sourcePaths);
  });

  it("refuses a summary whose fields do not agree, or that is not of its shape", () => {
    for (const bad of [
      summary({ id: "0123" }),
      summary({ writtenAtMs: -1 }),
      summary({ writtenAtMs: 1.5 }),
      summary({ file: null }),
      summary({ fileRevision: null }),
      summary({ fileRevision: "A".repeat(64) }),
      summary({ file: null, fileRevision: null, saved: true }),
      summary({ segmentCount: "1" }),
      summary({ sourcePaths: [1] }),
      summary({ proposedPath: 3 }),
      summary({ extra: true }),
      { ...summary(), saved: undefined },
      // The backend validates the document: a segment names a clip, and a clip a source.
      summary({ segmentCount: 2, sourcePaths: [] }),
      // A source path is a text that is not empty and has no NUL.
      summary({ sourcePaths: [""] }),
      summary({ sourcePaths: ["/clips/a\0.mp4"] }),
    ]) {
      expect(() => validateAutosaveListResult(list([bad]))).toThrow(TypeError);
    }
    expect(() => validateAutosaveListResult(list([summary(), summary()]))).toThrow(
      TypeError,
    );
  });

  it("keeps what the later checks of the page handle", () => {
    // A relative source path, two sources at one path, and a file that is not a path are left
    // to the checks of a restore and of an open.
    const entries = validateAutosaveListResult(
      list([
        summary({ sourcePaths: ["clips/a.mp4", "clips/a.mp4"] }),
        summary({ id: OTHER_ID, file: "cut.qcproj", segmentCount: 0, sourcePaths: [] }),
      ]),
    ).entries;
    expect(entries).toHaveLength(2);
  });
});

describe("the list answer", () => {
  it("validates a complete list, a partial list, and a list of no owner", () => {
    expect(
      validateAutosaveListResult({
        owner: true,
        status: "failed",
        complete: false,
        entries: [summary()],
        error: { code: "readFailed" },
      }).entries,
    ).toHaveLength(1);
    expect(
      validateAutosaveListResult({
        owner: false,
        status: "notOwner",
        complete: false,
        entries: [],
      }),
    ).toEqual({ owner: false, status: "notOwner", complete: false, entries: [] });
  });

  it("refuses a list that is not consistent", () => {
    for (const bad of [
      { owner: true, status: "done", complete: false, entries: [] },
      {
        owner: true,
        status: "failed",
        complete: true,
        entries: [],
        error: { code: "x" },
      },
      { owner: false, status: "notOwner", complete: false, entries: [summary()] },
      { owner: true, status: "staleSession", complete: false, entries: [summary()] },
      { owner: true, status: "refused", complete: false, entries: [] },
      ...["entryNotFound", "writeFailed", "invalidEntryId", "documentRefused"].map(
        (code) => ({
          owner: true,
          status: "failed",
          complete: false,
          entries: [],
          error:
            code === "documentRefused"
              ? { code, project: { code: "tooLarge" } }
              : { code },
        }),
      ),
      {
        owner: false,
        status: "failed",
        complete: false,
        entries: [],
        error: { code: "readFailed" },
      },
    ]) {
      expect(() => validateAutosaveListResult(bad)).toThrow(TypeError);
    }
  });
});

describe("the read answer", () => {
  const read = (entry: unknown) => ({ owner: true, status: "done", entry });

  it("validates an entry whose summary agrees with its document", () => {
    const result = validateAutosaveReadResult(
      read({
        summary: summary(),
        project: document(),
        candidates: [["/clips/a.mp4"]],
      }),
      ID,
    );
    expect(result.entry?.summary.id).toBe(ID);
    expect(result.entry?.project.segments).toHaveLength(1);
    expect(result.entry?.candidates).toEqual([["/clips/a.mp4"]]);
    expect(
      validateAutosaveReadResult({
        owner: true,
        status: "failed",
        error: { code: "entryNotFound" },
      }).error?.code,
    ).toBe("entryNotFound");
  });

  it("refuses an entry that is not the entry of the request, or whose parts do not agree", () => {
    const entry = (overrides: Record<string, unknown>) =>
      read({
        summary: summary(),
        project: document(),
        candidates: [["/clips/a.mp4"]],
        ...overrides,
      });
    expect(() => validateAutosaveReadResult(entry({}), OTHER_ID)).toThrow(TypeError);
    for (const bad of [
      entry({ summary: summary({ segmentCount: 2 }) }),
      entry({ summary: summary({ sourcePaths: ["/clips/b.mp4"] }) }),
      entry({ candidates: [["/elsewhere/a.mp4"]] }),
      entry({ candidates: [] }),
      entry({
        project: {
          ...document(),
          sources: [{ ...source("/clips/a.mp4"), relPath: "a.mp4" }],
        },
      }),
      { owner: true, status: "done" },
      {
        owner: true,
        status: "failed",
        entry: undefined,
        error: { code: "readFailed" },
      },
    ]) {
      expect(() => validateAutosaveReadResult(bad, ID)).toThrow(TypeError);
    }
  });
});

describe("the find answer", () => {
  it("validates the entries of the file of the request, and a partial answer", () => {
    expect(
      validateAutosaveFindResult(
        { owner: true, status: "done", entries: [summary()] },
        FILE,
      ).entries,
    ).toHaveLength(1);
    expect(
      validateAutosaveFindResult(
        {
          owner: true,
          status: "failed",
          entries: [summary()],
          error: { code: "readFailed" },
        },
        FILE,
      ).status,
    ).toBe("failed");
  });

  it("refuses an entry of another file, and entries for a process that is not the owner", () => {
    expect(() =>
      validateAutosaveFindResult(
        { owner: true, status: "done", entries: [summary({ file: "/other.qcproj" })] },
        FILE,
      ),
    ).toThrow(TypeError);
    expect(() =>
      validateAutosaveFindResult(
        { owner: false, status: "notOwner", entries: [summary()] },
        FILE,
      ),
    ).toThrow(TypeError);
  });
});

describe("the match answer", () => {
  const PATHS = ["/clips/a.mp4"];

  it("validates each entry and whether its file holds it", () => {
    const result = validateAutosaveMatchResult(
      {
        owner: true,
        status: "done",
        entries: [
          { summary: summary({ saved: true }), fileHolds: true },
          {
            summary: summary({ id: OTHER_ID, file: null, fileRevision: null }),
            fileHolds: false,
          },
        ],
      },
      PATHS,
    );
    expect(result.entries.map((entry) => entry.fileHolds)).toEqual([true, false]);
  });

  it("refuses a file that holds an entry with no file, and an entry of no source of the request", () => {
    for (const entries of [
      [{ summary: summary({ file: null, fileRevision: null }), fileHolds: true }],
      [{ summary: summary({ sourcePaths: ["/clips/b.mp4"] }), fileHolds: false }],
      [{ summary: summary(), fileHolds: "yes" }],
      [{ summary: summary() }],
    ]) {
      expect(() =>
        validateAutosaveMatchResult({ owner: true, status: "done", entries }, PATHS),
      ).toThrow(TypeError);
    }
  });

  it("refuses entries of one file and one revision that disagree whether the file holds them", () => {
    const THIRD = "00000000000000cc";
    const entry = (id: string, fileRevision: string, fileHolds: boolean) => ({
      summary: summary({ id, fileRevision }),
      fileHolds,
    });
    const answer = (entries: object[]) => ({ owner: true, status: "done", entries });
    const OTHER_REVISION = "b".repeat(64);
    expect(() =>
      validateAutosaveMatchResult(
        answer([entry(ID, REVISION, true), entry(OTHER_ID, REVISION, false)]),
        PATHS,
      ),
    ).toThrow(TypeError);
    // The file has one revision now: two revisions cannot both be held.
    expect(() =>
      validateAutosaveMatchResult(
        answer([entry(ID, REVISION, true), entry(OTHER_ID, OTHER_REVISION, true)]),
        PATHS,
      ),
    ).toThrow(TypeError);
    // One revision held, another not, and a third entry of the held revision: consistent.
    expect(
      validateAutosaveMatchResult(
        answer([
          entry(ID, REVISION, true),
          entry(OTHER_ID, OTHER_REVISION, false),
          entry(THIRD, REVISION, true),
        ]),
        PATHS,
      ).entries,
    ).toHaveLength(3);
    // Another file can hold its own revision.
    expect(
      validateAutosaveMatchResult(
        answer([
          entry(ID, REVISION, true),
          {
            summary: summary({
              id: OTHER_ID,
              file: "/Users/me/Cuts/Other.qcproj",
              fileRevision: OTHER_REVISION,
            }),
            fileHolds: true,
          },
        ]),
        PATHS,
      ).entries,
    ).toHaveLength(2);
  });

  it("takes only an absolute file as a file that holds an entry", () => {
    const holds = (file: string) => ({
      owner: true,
      status: "done",
      entries: [{ summary: summary({ file }), fileHolds: true }],
    });
    for (const file of [
      "cut.qcproj",
      "./cut.qcproj",
      "Cuts/cut.qcproj",
      "C:cut.qcproj",
      "",
      // A UNC prefix needs a server and a share.
      "\\\\server",
      "\\\\server\\",
      "\\\\server\\\\share\\cut.qcproj",
      "\\\\\\share\\cut.qcproj",
      // A device prefix needs its separator.
      "\\\\.",
      // A root with no prefix is relative on Windows, and not a root on macOS.
      "\\Cuts\\cut.qcproj",
    ]) {
      expect(() => validateAutosaveMatchResult(holds(file), PATHS)).toThrow(TypeError);
    }
    for (const file of [
      "/Users/me/cut.qcproj",
      "C:\\Cuts\\cut.qcproj",
      "D:/Cuts/cut.qcproj",
      "\\\\server\\share\\cut.qcproj",
      // Either separator counts after the two leading separators of a UNC prefix.
      "\\/server\\share\\cut.qcproj",
      "\\\\server/share/cut.qcproj",
      "\\\\server\\share",
      // The verbatim forms: a drive, a UNC path, and another name.
      "\\\\?\\C:\\Cuts\\cut.qcproj",
      "\\\\?\\UNC\\server\\share\\cut.qcproj",
      "\\\\?\\Volume{0}\\cut.qcproj",
      // With a `/`, `\\?` is no verbatim prefix but the UNC prefix of the server `?`.
      "\\\\?/C:/cut.qcproj",
      // A device path.
      "\\\\.\\pipe\\cut",
      "\\\\./pipe/cut",
    ]) {
      expect(validateAutosaveMatchResult(holds(file), PATHS).entries).toHaveLength(1);
    }
    // A relative file that does not hold the entry is left to the later checks.
    expect(
      validateAutosaveMatchResult(
        {
          owner: true,
          status: "done",
          entries: [{ summary: summary({ file: "cut.qcproj" }), fileHolds: false }],
        },
        PATHS,
      ).entries,
    ).toHaveLength(1);
  });
});

describe("the failure codes of the commands with entries", () => {
  const failedEntries = (code: string, owner = true) => ({
    owner,
    status: "failed",
    entries: [],
    error: { code },
  });

  it("takes each code that the backend answers", () => {
    for (const code of ["renameFailed", "readFailed"]) {
      expect(validateAutosaveFindResult(failedEntries(code), FILE).error?.code).toBe(
        code,
      );
      expect(validateAutosaveMatchResult(failedEntries(code), []).error?.code).toBe(
        code,
      );
    }
    expect(
      validateAutosaveFindResult(failedEntries("commandExecutionFailed", false), FILE)
        .status,
    ).toBe("failed");
    for (const code of [
      "invalidEntryId",
      "renameFailed",
      "entryNotFound",
      "readFailed",
      "invalidRecoveryFile",
      "unsupportedRecoveryVersion",
    ]) {
      expect(
        validateAutosaveReadResult({ owner: true, status: "failed", error: { code } })
          .error?.code,
      ).toBe(code);
    }
  });

  it("gives no entry after a failure of the renames, and keeps the entries of a failed read", () => {
    const withEntry = (code: string) => ({
      owner: true,
      status: "failed",
      entries: [summary()],
      error: { code },
    });
    const matchedWithEntry = (code: string) => ({
      owner: true,
      status: "failed",
      entries: [{ summary: summary(), fileHolds: false }],
      error: { code },
    });
    expect(() => validateAutosaveFindResult(withEntry("renameFailed"), FILE)).toThrow(
      TypeError,
    );
    expect(() => validateAutosaveMatchResult(matchedWithEntry("renameFailed"))).toThrow(
      TypeError,
    );
    expect(() =>
      validateAutosaveListResult({ ...withEntry("renameFailed"), complete: false }),
    ).toThrow(TypeError);
    expect(
      validateAutosaveFindResult(withEntry("readFailed"), FILE).entries,
    ).toHaveLength(1);
    expect(
      validateAutosaveMatchResult(matchedWithEntry("readFailed")).entries,
    ).toHaveLength(1);
    for (const code of ["readFailed", "removeFailed"]) {
      expect(
        validateAutosaveListResult({ ...withEntry(code), complete: false }).entries,
      ).toHaveLength(1);
    }
    expect(
      validateAutosaveFindResult(
        { owner: true, status: "failed", entries: [], error: { code: "renameFailed" } },
        FILE,
      ).error?.code,
    ).toBe("renameFailed");
  });

  it("refuses each code that the command never answers", () => {
    for (const code of [
      "removeFailed",
      "entryNotFound",
      "invalidEntryId",
      "writeFailed",
    ]) {
      expect(() => validateAutosaveFindResult(failedEntries(code), FILE)).toThrow(
        TypeError,
      );
      expect(() => validateAutosaveMatchResult(failedEntries(code), [])).toThrow(
        TypeError,
      );
    }
    expect(() =>
      validateAutosaveFindResult(failedEntries("readFailed", false)),
    ).toThrow(TypeError);
    for (const code of ["writeFailed", "removeFailed", "invalidKeepCount"]) {
      expect(() =>
        validateAutosaveReadResult({ owner: true, status: "failed", error: { code } }),
      ).toThrow(TypeError);
    }
    expect(() =>
      validateAutosaveReadResult({
        owner: true,
        status: "failed",
        error: { code: "commandExecutionFailed" },
      }),
    ).toThrow(TypeError);
  });
});

describe("normalizeAutosaveCommandError", () => {
  it("normalizes a rejection with no English sentence of the page", () => {
    const own = new AutosaveCommandError({ code: "entryNotFound" });
    expect(normalizeAutosaveCommandError(own)).toBe(own);
    expect(normalizeAutosaveCommandError({ code: "invalidKeepCount" }).code).toBe(
      "invalidKeepCount",
    );
    expect(normalizeAutosaveCommandError({ code: "nope", detail: "x" })).toMatchObject({
      code: "unknown",
      detail: "x",
    });
    expect(normalizeAutosaveCommandError("ipc failed")).toMatchObject({
      code: "unknown",
      detail: "ipc failed",
    });
    const local = normalizeAutosaveCommandError(new TypeError("bad shape"));
    expect(local.code).toBe("unknown");
    expect(local.detail).toBeUndefined();
  });

  it("knows each code of the Rust enum, and the fallback", () => {
    // The Rust enum is the one list of the codes; a code that only Rust knows would make each
    // answer that carries it fail the validation.
    const source = readFileSync(
      fileURLToPath(new URL("../../../src-tauri/src/recovery/mod.rs", import.meta.url)),
      "utf8",
    );
    const body = /pub enum RecoveryErrorCode \{([\s\S]*?)\n\}/.exec(source);
    expect(body).not.toBeNull();
    const variants = Array.from(
      body![1].matchAll(/^\s{4}([A-Z][A-Za-z0-9]*),$/gm),
      (match) => match[1].charAt(0).toLowerCase() + match[1].slice(1),
    );
    expect(variants).toContain("invalidKeepCount");
    expect([...BACKEND_AUTOSAVE_ERROR_CODES].sort()).toEqual([...variants].sort());
    expect(AUTOSAVE_ERROR_CODES[AUTOSAVE_ERROR_CODES.length - 1]).toBe("unknown");
  });
});
