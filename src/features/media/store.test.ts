import { describe, expect, it, vi } from "vitest";
import { createMediaStore, mediaStore } from "./store";
import { ImportMediaError, type ImportMediaResult } from "./types";
import type { FrameCount, Pts, TickCount } from "@/types/project";

function createDeferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function createFakeMediaResult(fileName: string): ImportMediaResult {
  return {
    path: `/media/${fileName}`,
    fileName,
    size: 1048576,
    mtime: 1724976000,
    probe: {
      formatNames: ["mov", "mp4"],
      formatLongName: "QuickTime / MOV",
      formatStartTime: null,
      videoCodec: "h264",
      videoProfile: "High",
      pixelFormat: "yuv420p",
      bitDepth: 8,
      width: 1920,
      height: 1080,
      videoStreamIndex: 0,
      videoTimeBase: { n: 1, d: 90000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "900000" as TickCount,
      approximateDurationSeconds: 10.0,
      avgFrameRate: { n: 30, d: 1 },
      rFrameRate: { n: 30, d: 1 },
      reportedFrameCount: "300" as FrameCount,
      sampleAspectRatio: null,
      rotation: 0,
      videoEndPts: null,
      audio: null,
    },
  };
}

describe("Media Store", () => {
  describe("Initial State", () => {
    it("starts with idle status, null media, and null error", () => {
      const store = createMediaStore();
      const state = store.getState();

      expect(state.status).toBe("idle");
      expect(state.media).toBeNull();
      expect(state.error).toBeNull();
    });

    it("respects optional initial state parameters", () => {
      const initialMedia = createFakeMediaResult("initial.mp4");
      const store = createMediaStore(
        {},
        {
          status: "ready",
          media: initialMedia,
        },
      );
      const state = store.getState();

      expect(state.status).toBe("ready");
      expect(state.media).toEqual(initialMedia);
      expect(state.error).toBeNull();
    });
  });

  describe("Single Request Lifecycle", () => {
    it("transitions idle -> loading -> ready on successful import", async () => {
      const mediaResult = createFakeMediaResult("test.mp4");
      const importMediaMock = vi.fn().mockResolvedValue(mediaResult);
      const store = createMediaStore({ importMedia: importMediaMock });

      const importPromise = store.getState().importPath("/media/test.mp4");

      // Verify immediate transition to loading state
      expect(store.getState().status).toBe("loading");
      expect(store.getState().media).toBeNull();
      expect(store.getState().error).toBeNull();

      const result = await importPromise;

      expect(result).toEqual(mediaResult);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().media).toEqual(mediaResult);
      expect(store.getState().error).toBeNull();
      expect(importMediaMock).toHaveBeenCalledWith("/media/test.mp4");
    });

    it("tells the import only of a file of an MCP client (ADR 122)", async () => {
      const importMediaMock = vi.fn().mockResolvedValue(createFakeMediaResult("a.mp4"));
      const store = createMediaStore({ importMedia: importMediaMock });

      await store.getState().importPath("/in/a.mp4", { mcp: true });
      await store.getState().importPath("/in/a.mp4");

      expect(importMediaMock.mock.calls).toEqual([["/in/a.mp4", true], ["/in/a.mp4"]]);
    });

    it("transitions idle -> loading -> error on failed import", async () => {
      const importMediaMock = vi.fn().mockRejectedValue(
        new ImportMediaError({
          code: "pathNotFound",
          detail: "File does not exist",
        }),
      );
      const store = createMediaStore({ importMedia: importMediaMock });

      const importPromise = store.getState().importPath("/media/missing.mp4");

      expect(store.getState().status).toBe("loading");

      const result = await importPromise;

      expect(result).toBeNull();
      expect(store.getState().status).toBe("error");
      expect(store.getState().media).toBeNull();
      expect(store.getState().error?.code).toBe("pathNotFound");
      expect(store.getState().error?.detail).toBe("File does not exist");
    });

    it("recovers from error state on subsequent successful import", async () => {
      const mediaResult = createFakeMediaResult("good.mp4");
      let shouldFail = true;
      const importMediaMock = vi.fn().mockImplementation(() => {
        if (shouldFail) {
          return Promise.reject(new ImportMediaError({ code: "invalidPath" }));
        }
        return Promise.resolve(mediaResult);
      });
      const store = createMediaStore({ importMedia: importMediaMock });

      await store.getState().importPath("/media/bad.mp4");
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("invalidPath");

      shouldFail = false;
      await store.getState().importPath("/media/good.mp4");
      expect(store.getState().status).toBe("ready");
      expect(store.getState().media).toEqual(mediaResult);
      expect(store.getState().error).toBeNull();
    });
  });

  describe("Replacement Semantics & Preserving Current Media", () => {
    it("preserves currently loaded media while a replacement is loading", async () => {
      const initialMedia = createFakeMediaResult("initial.mp4");
      const deferred = createDeferred<ImportMediaResult>();
      const store = createMediaStore(
        { importMedia: () => deferred.promise },
        { status: "ready", media: initialMedia },
      );

      expect(store.getState().media).toEqual(initialMedia);

      void store.getState().importPath("/media/replacement.mp4");

      // While loading, previous media must remain intact
      expect(store.getState().status).toBe("loading");
      expect(store.getState().media).toEqual(initialMedia);
      expect(store.getState().error).toBeNull();

      const replacementMedia = createFakeMediaResult("replacement.mp4");
      deferred.resolve(replacementMedia);
      await Promise.resolve();

      expect(store.getState().status).toBe("ready");
      expect(store.getState().media).toEqual(replacementMedia);
    });

    it("preserves currently loaded media when a replacement fails", async () => {
      const initialMedia = createFakeMediaResult("initial.mp4");
      const importMediaMock = vi.fn().mockRejectedValue(
        new ImportMediaError({
          code: "ffprobeProcessFailed",
          detail: "Invalid stream format",
          exitCode: 1,
        }),
      );
      const store = createMediaStore(
        { importMedia: importMediaMock },
        { status: "ready", media: initialMedia },
      );

      const result = await store.getState().importPath("/media/corrupt.mp4");

      expect(result).toBeNull();
      // Status is error, but the editor is not blanked (media preserved)
      expect(store.getState().status).toBe("error");
      expect(store.getState().media).toEqual(initialMedia);
      expect(store.getState().error?.code).toBe("ffprobeProcessFailed");
      expect(store.getState().error?.detail).toBe("Invalid stream format");
      expect(store.getState().error?.exitCode).toBe(1);
    });
  });

  describe("Reset Action", () => {
    it("resets store state to idle, null media, and null error", () => {
      const store = createMediaStore(
        {},
        {
          status: "ready",
          media: createFakeMediaResult("test.mp4"),
          error: null,
        },
      );

      store.getState().reset();

      expect(store.getState().status).toBe("idle");
      expect(store.getState().media).toBeNull();
      expect(store.getState().error).toBeNull();
    });

    it("invalidates in-flight requests so late completions do not overwrite reset state", async () => {
      const deferred = createDeferred<ImportMediaResult>();
      const store = createMediaStore({
        importMedia: () => deferred.promise,
      });

      const importPromise = store.getState().importPath("/media/test.mp4");
      expect(store.getState().status).toBe("loading");

      store.getState().reset();
      expect(store.getState().status).toBe("idle");
      expect(store.getState().media).toBeNull();

      deferred.resolve(createFakeMediaResult("test.mp4"));
      const result = await importPromise;

      expect(result).toBeNull();
      expect(store.getState().status).toBe("idle");
      expect(store.getState().media).toBeNull();
    });
  });

  describe("Concurrent Requests (Latest-Selection-Wins)", () => {
    it("ignores stale success when a newer request completes first", async () => {
      const req1 = createDeferred<ImportMediaResult>();
      const req2 = createDeferred<ImportMediaResult>();

      const importMediaMock = vi.fn().mockImplementation((path: string) => {
        if (path.includes("first")) return req1.promise;
        return req2.promise;
      });

      const store = createMediaStore({ importMedia: importMediaMock });

      const p1 = store.getState().importPath("/media/first.mp4");
      const p2 = store.getState().importPath("/media/second.mp4");

      const media1 = createFakeMediaResult("first.mp4");
      const media2 = createFakeMediaResult("second.mp4");

      // Req2 (newer) finishes first
      req2.resolve(media2);
      const res2 = await p2;

      expect(res2).toEqual(media2);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().media).toEqual(media2);

      // Req1 (older) finishes later
      req1.resolve(media1);
      const res1 = await p1;

      expect(res1).toBeNull();
      // State MUST remain at second.mp4
      expect(store.getState().status).toBe("ready");
      expect(store.getState().media).toEqual(media2);
      expect(store.getState().error).toBeNull();
    });

    it("ignores stale failure when a newer request completes successfully", async () => {
      const req1 = createDeferred<ImportMediaResult>();
      const req2 = createDeferred<ImportMediaResult>();

      const importMediaMock = vi.fn().mockImplementation((path: string) => {
        if (path.includes("first")) return req1.promise;
        return req2.promise;
      });

      const store = createMediaStore({ importMedia: importMediaMock });

      const p1 = store.getState().importPath("/media/first.mp4");
      const p2 = store.getState().importPath("/media/second.mp4");

      const media2 = createFakeMediaResult("second.mp4");

      // Newer request succeeds
      req2.resolve(media2);
      const res2 = await p2;
      expect(res2).toEqual(media2);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().media).toEqual(media2);

      // Older request fails later
      req1.reject(new ImportMediaError({ code: "pathNotFound" }));
      const res1 = await p1;

      expect(res1).toBeNull();
      // State MUST remain ready with second.mp4 and NO error
      expect(store.getState().status).toBe("ready");
      expect(store.getState().media).toEqual(media2);
      expect(store.getState().error).toBeNull();
    });

    it("ignores stale success when a newer request failed", async () => {
      const req1 = createDeferred<ImportMediaResult>();
      const req2 = createDeferred<ImportMediaResult>();

      const importMediaMock = vi.fn().mockImplementation((path: string) => {
        if (path.includes("first")) return req1.promise;
        return req2.promise;
      });

      const initialMedia = createFakeMediaResult("initial.mp4");
      const store = createMediaStore(
        { importMedia: importMediaMock },
        { status: "ready", media: initialMedia },
      );

      const p1 = store.getState().importPath("/media/first.mp4");
      const p2 = store.getState().importPath("/media/second.mp4");

      // Newer request fails
      req2.reject(new ImportMediaError({ code: "assetScopeDenied" }));
      const res2 = await p2;
      expect(res2).toBeNull();
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("assetScopeDenied");
      expect(store.getState().media).toEqual(initialMedia);

      // Older request succeeds later
      req1.resolve(createFakeMediaResult("first.mp4"));
      const res1 = await p1;

      expect(res1).toBeNull();
      // State MUST remain at error from req2, not overwritten by req1
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("assetScopeDenied");
      expect(store.getState().media).toEqual(initialMedia);
    });

    it("ignores stale failure when a newer request also failed", async () => {
      const req1 = createDeferred<ImportMediaResult>();
      const req2 = createDeferred<ImportMediaResult>();

      const importMediaMock = vi.fn().mockImplementation((path: string) => {
        if (path.includes("first")) return req1.promise;
        return req2.promise;
      });

      const store = createMediaStore({ importMedia: importMediaMock });

      const p1 = store.getState().importPath("/media/first.mp4");
      const p2 = store.getState().importPath("/media/second.mp4");

      // Newer request fails first with E2
      req2.reject(new ImportMediaError({ code: "ffmpegPairMissing" }));
      await p2;
      expect(store.getState().error?.code).toBe("ffmpegPairMissing");

      // Older request fails later with E1
      req1.reject(new ImportMediaError({ code: "invalidPath" }));
      await p1;

      // State MUST keep error from req2
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("ffmpegPairMissing");
    });

    it("handles multiple interleaved requests and only lets the latest win", async () => {
      const deferreds = [
        createDeferred<ImportMediaResult>(),
        createDeferred<ImportMediaResult>(),
        createDeferred<ImportMediaResult>(),
        createDeferred<ImportMediaResult>(),
      ];

      const importMediaMock = vi.fn().mockImplementation((path: string) => {
        const match = path.match(/file-(\d+)/);
        const index = match ? parseInt(match[1], 10) : -1;
        return deferreds[index].promise;
      });

      const store = createMediaStore({ importMedia: importMediaMock });

      const promises = [
        store.getState().importPath("/media/file-0.mp4"),
        store.getState().importPath("/media/file-1.mp4"),
        store.getState().importPath("/media/file-2.mp4"),
        store.getState().importPath("/media/file-3.mp4"),
      ];

      // Resolve in random out-of-order sequence: 1, 3, 0, 2
      deferreds[1].resolve(createFakeMediaResult("file-1.mp4"));
      deferreds[3].resolve(createFakeMediaResult("file-3.mp4"));
      deferreds[0].resolve(createFakeMediaResult("file-0.mp4"));
      deferreds[2].reject(new ImportMediaError({ code: "invalidPath" }));

      const results = await Promise.all(promises);

      expect(results[0]).toBeNull();
      expect(results[1]).toBeNull();
      expect(results[2]).toBeNull();
      expect(results[3]).toEqual(createFakeMediaResult("file-3.mp4"));

      expect(store.getState().status).toBe("ready");
      expect(store.getState().media?.fileName).toBe("file-3.mp4");
      expect(store.getState().error).toBeNull();
    });
  });

  describe("Report Error Action", () => {
    it("reports an error while preserving existing media", () => {
      const initialMedia = createFakeMediaResult("initial.mp4");
      const store = createMediaStore(
        {},
        {
          status: "ready",
          media: initialMedia,
          error: null,
        },
      );

      store.getState().reportError(
        new ImportMediaError({
          code: "dialogFailed",
          detail: "Dialog cancelled abnormally",
        }),
      );

      expect(store.getState().status).toBe("error");
      expect(store.getState().media).toEqual(initialMedia);
      expect(store.getState().error?.code).toBe("dialogFailed");
      expect(store.getState().error?.detail).toBe("Dialog cancelled abnormally");
    });

    it("normalizes unknown errors passed to reportError", () => {
      const store = createMediaStore();

      store.getState().reportError("Unknown failure");

      expect(store.getState().status).toBe("error");
      expect(store.getState().media).toBeNull();
      expect(store.getState().error?.code).toBe("unknown");
      expect(store.getState().error?.detail).toBe("Unknown failure");
    });

    it("invalidates in-flight requests so late completions do not overwrite the error state", async () => {
      const deferred = createDeferred<ImportMediaResult>();
      const store = createMediaStore({
        importMedia: () => deferred.promise,
      });

      const importPromise = store.getState().importPath("/media/test.mp4");
      expect(store.getState().status).toBe("loading");

      store.getState().reportError(new ImportMediaError({ code: "dialogFailed" }));
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("dialogFailed");

      // Late resolution of earlier in-flight import
      deferred.resolve(createFakeMediaResult("test.mp4"));
      const result = await importPromise;

      expect(result).toBeNull();
      expect(store.getState().status).toBe("error");
      expect(store.getState().media).toBeNull();
      expect(store.getState().error?.code).toBe("dialogFailed");
    });
  });

  describe("dismissError", () => {
    it("clears a failed replacement and keeps the loaded media ready", async () => {
      const loaded = createFakeMediaResult("loaded.mp4");
      const store = createMediaStore(
        {
          importMedia: vi
            .fn()
            .mockRejectedValue({ code: "ffprobeProcessFailed", detail: "moov atom" }),
        },
        { status: "ready", media: loaded },
      );

      await store.getState().importPath("/media/broken.mp4");
      expect(store.getState().status).toBe("error");

      store.getState().dismissError();

      const state = store.getState();
      expect(state.status).toBe("ready");
      expect(state.media).toBe(loaded);
      expect(state.error).toBeNull();
    });

    it("returns to the idle empty state when no media is loaded", () => {
      const store = createMediaStore();
      store.getState().reportError({ code: "ffmpegPairMissing" });
      expect(store.getState().status).toBe("error");

      store.getState().dismissError();

      const state = store.getState();
      expect(state.status).toBe("idle");
      expect(state.media).toBeNull();
      expect(state.error).toBeNull();
    });

    it("does nothing while an import is loading, so the import still completes", async () => {
      const deferred = createDeferred<ImportMediaResult>();
      const store = createMediaStore({ importMedia: () => deferred.promise });
      const importPromise = store.getState().importPath("/media/next.mp4");
      const before = store.getState();

      store.getState().dismissError();
      expect(store.getState()).toBe(before);

      const next = createFakeMediaResult("next.mp4");
      deferred.resolve(next);
      await expect(importPromise).resolves.toBe(next);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().media).toBe(next);
    });

    it("clears the error it names while the store still holds it", () => {
      const store = createMediaStore();
      store.getState().reportError({ code: "ffprobeProcessFailed", detail: "a" });
      const shown = store.getState().error;
      expect(shown).not.toBeNull();

      store.getState().dismissError(shown ?? undefined);

      expect(store.getState().status).toBe("idle");
      expect(store.getState().error).toBeNull();
    });

    it("keeps a newer error with the same code when a stale one is dismissed", () => {
      const store = createMediaStore();
      store.getState().reportError({ code: "ffprobeProcessFailed", detail: "first" });
      const stale = store.getState().error;
      // A second import fails with the same code before the notice renders the new error.
      store.getState().reportError({ code: "ffprobeProcessFailed", detail: "second" });
      const newer = store.getState().error;
      expect(newer).not.toBe(stale);
      const listener = vi.fn();
      store.subscribe(listener);

      store.getState().dismissError(stale ?? undefined);

      expect(store.getState().status).toBe("error");
      expect(store.getState().error).toBe(newer);
      expect(listener).not.toHaveBeenCalled();
    });

    it("does not notify subscribers when there is no error", () => {
      const store = createMediaStore();
      const listener = vi.fn();
      store.subscribe(listener);

      store.getState().dismissError();

      expect(listener).not.toHaveBeenCalled();
    });
  });

  describe("A revision that the session has (ADR 072)", () => {
    it("keeps the facts of the known source, and answers with them", async () => {
      const first = createFakeMediaResult("known-revision.mp4");
      // The same revision, probed again with another end and fingerprint.
      const second: ImportMediaResult = {
        ...createFakeMediaResult("known-revision.mp4"),
        probe: {
          ...createFakeMediaResult("known-revision.mp4").probe,
          videoEndPts: "912345" as Pts,
        },
        fingerprint: { start: "0", fnv1a64: "0123456789abcdef" },
      };
      const importMediaMock = vi
        .fn()
        .mockResolvedValueOnce(first)
        .mockResolvedValueOnce(second);
      const store = createMediaStore({ importMedia: importMediaMock });

      const opened = await store.getState().importPath(first.path);
      const sourceId = Object.keys(store.getState().sources)[0];
      const again = await store.getState().importPath(first.path);

      expect(opened).toBe(first);
      expect(again).toEqual(first);
      expect(again?.probe.videoEndPts).toBeNull();
      expect(again && "fingerprint" in again).toBe(false);
      const state = store.getState();
      expect(Object.keys(state.sources)).toEqual([sourceId]);
      expect(state.sources[sourceId]).toEqual(first);
      expect(state.media).toEqual(first);
      // A new object, so the readers of `media` see a new open of the file.
      expect(state.media).toBe(again);
      expect(state.media).not.toBe(first);
    });

    it("records a new revision of the same path as a new source", async () => {
      const first = createFakeMediaResult("changed-revision.mp4");
      const changed: ImportMediaResult = { ...first, mtime: first.mtime + 1 };
      const importMediaMock = vi
        .fn()
        .mockResolvedValueOnce(first)
        .mockResolvedValueOnce(changed);
      const store = createMediaStore({ importMedia: importMediaMock });
      await store.getState().importPath(first.path);
      const again = await store.getState().importPath(first.path);
      expect(again).toBe(changed);
      expect(Object.values(store.getState().sources)).toEqual([first, changed]);
    });

    it("gives onAnswer the answer of this import, also when the store keeps other facts (ADR 089)", async () => {
      const first = createFakeMediaResult("answer.mp4");
      const second: ImportMediaResult = {
        ...first,
        fingerprint: { start: "0", fnv1a64: "0123456789abcdef" },
      };
      const importMediaMock = vi
        .fn()
        .mockResolvedValueOnce(first)
        .mockResolvedValueOnce(second);
      const store = createMediaStore({ importMedia: importMediaMock });
      const onAnswer = vi.fn();

      await store.getState().importPath(first.path, { onAnswer });
      const again = await store.getState().importPath(first.path, { onAnswer });

      expect(onAnswer.mock.calls).toEqual([[first], [second]]);
      // The store answers with the facts that it kept.
      expect(again).toEqual(first);
    });

    it("gives onAnswer nothing for a failure or for an answer that a later import replaced", async () => {
      const late = createDeferred<ImportMediaResult>();
      const importMediaMock = vi
        .fn()
        .mockReturnValueOnce(late.promise)
        .mockResolvedValueOnce(createFakeMediaResult("newer.mp4"))
        .mockRejectedValueOnce(new Error("probe failed"));
      const store = createMediaStore({ importMedia: importMediaMock });
      const onStale = vi.fn();
      const onNewer = vi.fn();
      const onFailure = vi.fn();

      const stale = store
        .getState()
        .importPath("/media/late.mp4", { onAnswer: onStale });
      await store.getState().importPath("/media/newer.mp4", { onAnswer: onNewer });
      late.resolve(createFakeMediaResult("late.mp4"));
      await expect(stale).resolves.toBeNull();
      await store.getState().importPath("/media/broken.mp4", { onAnswer: onFailure });

      expect(onStale).not.toHaveBeenCalled();
      expect(onNewer).toHaveBeenCalledTimes(1);
      expect(onFailure).not.toHaveBeenCalled();
    });
  });

  describe("refuse (ADR 109)", () => {
    it("fails with the error of refuse, and keeps the media and the sources", async () => {
      const kept = createFakeMediaResult("kept.mp4");
      const other = createFakeMediaResult("other.mp4");
      const store = createMediaStore({
        importMedia: (path) => Promise.resolve(path === kept.path ? kept : other),
      });
      await store.getState().importPath(kept.path, { refuse: () => null });
      const before = store.getState();
      expect(before.media).toBe(kept);

      const error = new ImportMediaError({ code: "audioNextToVideo" });
      const refuse = vi.fn(() => error);
      const refused = store.getState().importPath(other.path, { refuse });
      await expect(refused).resolves.toBeNull();
      expect(refuse.mock.calls).toEqual([[other]]);
      expect(store.getState()).toMatchObject({ status: "error", error });
      expect(store.getState().media).toBe(before.media);
      expect(store.getState().sources).toBe(before.sources);
    });

    it("asks refuse nothing for an answer that a later import replaced", async () => {
      const late = createDeferred<ImportMediaResult>();
      const importMedia = vi
        .fn()
        .mockReturnValueOnce(late.promise)
        .mockResolvedValueOnce(createFakeMediaResult("newer.mp4"));
      const store = createMediaStore({ importMedia });
      const refuse = vi.fn(() => new ImportMediaError({ code: "audioNextToVideo" }));
      const stale = store.getState().importPath("/media/late.mp4", { refuse });
      await store.getState().importPath("/media/newer.mp4");
      late.resolve(createFakeMediaResult("late.mp4"));
      await expect(stale).resolves.toBeNull();
      expect(refuse).not.toHaveBeenCalled();
      expect(store.getState().error).toBeNull();
    });
  });

  describe("replaceSources (ADR 072)", () => {
    it("holds exactly the given sources, with the media of the first clip", async () => {
      const late = createDeferred<ImportMediaResult>();
      const store = createMediaStore({ importMedia: () => late.promise });
      const pending = store.getState().importPath("/media/late.mp4");
      const first = createFakeMediaResult("first-of-open.mp4");
      store.getState().replaceSources({ s1: first }, first);
      expect(store.getState()).toMatchObject({
        status: "ready",
        media: first,
        sources: { s1: first },
        error: null,
      });
      // An import from before the open changes nothing when it ends.
      late.resolve(createFakeMediaResult("late.mp4"));
      await expect(pending).resolves.toBeNull();
      expect(store.getState().sources).toEqual({ s1: first });

      store.getState().replaceSources({}, null);
      expect(store.getState()).toMatchObject({
        status: "idle",
        media: null,
        sources: {},
      });
    });
  });

  describe("Default Store Singleton", () => {
    it("provides a default singleton store instance in idle state", () => {
      const state = mediaStore.getState();
      expect(state.status).toBe("idle");
      expect(state.media).toBeNull();
      expect(state.error).toBeNull();
      expect(typeof state.importPath).toBe("function");
      expect(typeof state.reportError).toBe("function");
      expect(typeof state.dismissError).toBe("function");
      expect(typeof state.reset).toBe("function");
    });
  });
});
