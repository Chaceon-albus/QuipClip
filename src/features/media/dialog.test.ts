import { describe, expect, it, vi } from "vitest";
import {
  hasMediaFileExtension,
  openMediaFileDialog,
  MEDIA_FILE_EXTENSIONS,
  VIDEO_FILE_EXTENSIONS,
} from "./dialog";
import { ImportMediaError, type ImportMediaResult } from "./types";
import {
  isSystemFileDialogOpen,
  subscribeSystemFileDialog,
} from "@/lib/systemFileDialog";
import type { FrameCount, Pts, TickCount } from "@/types/project";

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
      approximateDurationSeconds: 10,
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

describe("Media Dialog Orchestration", () => {
  const defaultFilterName = "Video Files";

  describe("Constants & Filter Configuration", () => {
    it("defines sensible video extensions supported by the editor", () => {
      expect(VIDEO_FILE_EXTENSIONS).toContain("mp4");
      expect(VIDEO_FILE_EXTENSIONS).toContain("mov");
      expect(VIDEO_FILE_EXTENSIONS).toContain("mkv");
      expect(VIDEO_FILE_EXTENSIONS).toContain("webm");
    });

    it("takes the audio files of ADR 109 too", () => {
      expect(new Set(MEDIA_FILE_EXTENSIONS)).toEqual(
        new Set([
          ...VIDEO_FILE_EXTENSIONS,
          ..."m4a mp3 wav flac aac ogg opus wma mka aiff aif".split(" "),
        ]),
      );
    });
  });

  describe("hasMediaFileExtension", () => {
    it("accepts every extension of the dialog filter", () => {
      for (const extension of MEDIA_FILE_EXTENSIONS) {
        expect(hasMediaFileExtension(`/media/clip.${extension}`)).toBe(true);
      }
    });

    it("ignores the letter case of the extension", () => {
      expect(hasMediaFileExtension("/media/CLIP.MP4")).toBe(true);
      expect(hasMediaFileExtension("/media/clip.WebM")).toBe(true);
    });

    it("reads the last extension of the name", () => {
      expect(hasMediaFileExtension("/media/clip.mp4.txt")).toBe(false);
      expect(hasMediaFileExtension("/media/clip.backup.mov")).toBe(true);
    });

    it("accepts a Windows path", () => {
      expect(hasMediaFileExtension("C:\\Users\\me\\Videos\\clip.mkv")).toBe(true);
      expect(hasMediaFileExtension("C:\\Users\\me\\clip.mp4\\notes")).toBe(false);
    });

    it("refuses a name with no extension or an unsupported one", () => {
      expect(hasMediaFileExtension("/media/clip")).toBe(false);
      expect(hasMediaFileExtension("/media/clip.")).toBe(false);
      expect(hasMediaFileExtension("/media/clip.txt")).toBe(false);
      expect(hasMediaFileExtension("")).toBe(false);
    });

    it("does not read a dot in a directory name as the extension", () => {
      expect(hasMediaFileExtension("/media/set.mp4/clip")).toBe(false);
    });

    it("does not read a leading dot as the extension", () => {
      expect(hasMediaFileExtension("/media/.mp4")).toBe(false);
    });
  });

  describe("File Selection Flow", () => {
    it("calls open with multiple: true, directory: false, and localized video filter", async () => {
      const openDialogMock = vi.fn().mockResolvedValue("/media/clip.mp4");
      const fakeResult = createFakeMediaResult("clip.mp4");
      const importPathMock = vi.fn().mockResolvedValue(fakeResult);
      const reportErrorMock = vi.fn();

      const result = await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: openDialogMock,
        importPath: importPathMock,
        reportError: reportErrorMock,
      });

      expect(openDialogMock).toHaveBeenCalledTimes(1);
      expect(openDialogMock).toHaveBeenCalledWith({
        multiple: true,
        directory: false,
        filters: [
          {
            name: "Video Files",
            extensions: [...MEDIA_FILE_EXTENSIONS],
          },
        ],
      });

      expect(importPathMock).toHaveBeenCalledTimes(1);
      expect(importPathMock).toHaveBeenCalledWith("/media/clip.mp4");
      expect(reportErrorMock).not.toHaveBeenCalled();
      expect(result).toBeUndefined();
    });

    it("imports each path of an array, in order", async () => {
      const openDialogMock = vi
        .fn()
        .mockResolvedValue(["/media/array_clip.mp4", "/media/second.mp4"]);
      const fakeResult = createFakeMediaResult("array_clip.mp4");
      const importPathMock = vi.fn().mockResolvedValue(fakeResult);

      const result = await openMediaFileDialog({
        filterName: "视频文件",
        openDialog: openDialogMock,
        importPath: importPathMock,
      });

      expect(openDialogMock).toHaveBeenCalledWith({
        multiple: true,
        directory: false,
        filters: [
          {
            name: "视频文件",
            extensions: [...MEDIA_FILE_EXTENSIONS],
          },
        ],
      });
      expect(importPathMock.mock.calls).toEqual([
        ["/media/array_clip.mp4"],
        ["/media/second.mp4"],
      ]);
      expect(result).toBeUndefined();
    });

    it("gives all the paths of one dialog to one call of openPaths, with the extensions of the caller (ADR 072)", async () => {
      const openDialogMock = vi
        .fn()
        .mockResolvedValue(["/media/a.mp4", " ", "/media/cut.qcproj"]);
      const importPathMock = vi.fn();
      const openPathsMock = vi.fn().mockResolvedValue(undefined);

      await openMediaFileDialog({
        filterName: "Videos and QuipClip Projects",
        extensions: ["mp4", "qcproj"],
        openDialog: openDialogMock,
        importPath: importPathMock,
        openPaths: openPathsMock,
      });

      expect(openDialogMock).toHaveBeenCalledWith({
        multiple: true,
        directory: false,
        filters: [
          { name: "Videos and QuipClip Projects", extensions: ["mp4", "qcproj"] },
        ],
      });
      expect(openPathsMock.mock.calls).toEqual([
        [["/media/a.mp4", "/media/cut.qcproj"]],
      ]);
      expect(importPathMock).not.toHaveBeenCalled();
    });

    it("does not call openPaths after a cancel", async () => {
      const openPathsMock = vi.fn();

      await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: vi.fn().mockResolvedValue(null),
        openPaths: openPathsMock,
      });

      expect(openPathsMock).not.toHaveBeenCalled();
    });
  });

  describe("Cancel & Empty Selection Flow", () => {
    it("treats dialog cancel (null result) as a strict no-op", async () => {
      const openDialogMock = vi.fn().mockResolvedValue(null);
      const importPathMock = vi.fn();
      const reportErrorMock = vi.fn();

      const result = await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: openDialogMock,
        importPath: importPathMock,
        reportError: reportErrorMock,
      });

      expect(result).toBeUndefined();
      expect(importPathMock).not.toHaveBeenCalled();
      expect(reportErrorMock).not.toHaveBeenCalled();
    });

    it("treats empty string or empty array as a strict no-op", async () => {
      const openDialogEmptyArray = vi.fn().mockResolvedValue([]);
      const importPathMock = vi.fn();
      const reportErrorMock = vi.fn();

      const resArray = await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: openDialogEmptyArray,
        importPath: importPathMock,
        reportError: reportErrorMock,
      });

      expect(resArray).toBeUndefined();
      expect(importPathMock).not.toHaveBeenCalled();
      expect(reportErrorMock).not.toHaveBeenCalled();

      const openDialogEmptyString = vi.fn().mockResolvedValue("");
      const resString = await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: openDialogEmptyString,
        importPath: importPathMock,
        reportError: reportErrorMock,
      });

      expect(resString).toBeUndefined();
      expect(importPathMock).not.toHaveBeenCalled();
      expect(reportErrorMock).not.toHaveBeenCalled();
    });
  });

  describe("Dialog Rejection & Error Normalization", () => {
    it("catches dialog rejection and reports dialogFailed with NO detail (never copying Error.message)", async () => {
      const dialogError = new Error("Dialog window crashed or IPC disconnected");
      const openDialogMock = vi.fn().mockRejectedValue(dialogError);
      const importPathMock = vi.fn();
      const reportErrorMock = vi.fn();

      const result = await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: openDialogMock,
        importPath: importPathMock,
        reportError: reportErrorMock,
      });

      expect(result).toBeUndefined();
      expect(importPathMock).not.toHaveBeenCalled();
      expect(reportErrorMock).toHaveBeenCalledTimes(1);

      const reported = reportErrorMock.mock.calls[0][0] as ImportMediaError;
      expect(reported).toBeInstanceOf(ImportMediaError);
      expect(reported.code).toBe("dialogFailed");
      expect(reported.detail).toBeUndefined(); // Never copy generic Error.message into detail
    });

    it("strips pre-normalized ImportMediaError rejections and reports dialogFailed with no detail or exitCode", async () => {
      const existingError = new ImportMediaError({
        code: "invalidPath",
        detail: "Path parsing failed",
        exitCode: 23,
      });
      const openDialogMock = vi.fn().mockRejectedValue(existingError);
      const reportErrorMock = vi.fn();

      const result = await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: openDialogMock,
        reportError: reportErrorMock,
      });

      expect(result).toBeUndefined();
      expect(reportErrorMock).toHaveBeenCalledTimes(1);
      const reported = reportErrorMock.mock.calls[0][0] as ImportMediaError;
      expect(reported).toBeInstanceOf(ImportMediaError);
      expect(reported.code).toBe("dialogFailed");
      expect(reported.detail).toBeUndefined();
      expect(reported.exitCode).toBeUndefined();
    });

    it("handles string rejections from openDialog without copying string into detail", async () => {
      const openDialogMock = vi.fn().mockRejectedValue("Permission denied");
      const reportErrorMock = vi.fn();

      const result = await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: openDialogMock,
        reportError: reportErrorMock,
      });

      expect(result).toBeUndefined();
      const reported = reportErrorMock.mock.calls[0][0] as ImportMediaError;
      expect(reported.code).toBe("dialogFailed");
      expect(reported.detail).toBeUndefined();
    });
  });

  describe("the shared count of the file dialogs of the system", () => {
    /** A dialog that stays open until the test settles it. */
    function pendingDialog() {
      let resolve!: (value: string | null) => void;
      let reject!: (error: Error) => void;
      const promise = new Promise<string | null>((res, rej) => {
        resolve = res;
        reject = rej;
      });
      return { openDialog: vi.fn().mockReturnValue(promise), resolve, reject };
    }

    it("is false while no dialog is open", () => {
      expect(isSystemFileDialogOpen()).toBe(false);
    });

    it("is true while the dialog is open, and false after a choice", async () => {
      const dialog = pendingDialog();
      const importPath = vi.fn().mockResolvedValue(null);
      const running = openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: dialog.openDialog,
        importPath,
      });

      expect(isSystemFileDialogOpen()).toBe(true);
      dialog.resolve("/media/clip.mp4");
      await running;
      expect(importPath).toHaveBeenCalledTimes(1);
      expect(isSystemFileDialogOpen()).toBe(false);
    });

    it("is false while the chosen file imports", async () => {
      // The dialog is closed when the import starts, so the menu may act again then.
      let openDuringImport: boolean | null = null;
      const importPath = vi.fn((): Promise<null> => {
        openDuringImport = isSystemFileDialogOpen();
        return Promise.resolve(null);
      });
      await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: vi.fn().mockResolvedValue("/media/clip.mp4"),
        importPath,
      });
      expect(openDuringImport).toBe(false);
    });

    it("is false after a cancel", async () => {
      const dialog = pendingDialog();
      const running = openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: dialog.openDialog,
      });
      dialog.resolve(null);
      await running;
      expect(isSystemFileDialogOpen()).toBe(false);
    });

    it("is false after the dialog fails", async () => {
      const dialog = pendingDialog();
      const running = openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: dialog.openDialog,
        reportError: vi.fn(),
      });
      expect(isSystemFileDialogOpen()).toBe(true);
      dialog.reject(new Error("dialog refused"));
      await running;
      expect(isSystemFileDialogOpen()).toBe(false);
    });

    it("is false after the opener throws before it returns a promise", async () => {
      const openDialog = vi.fn().mockImplementation(() => {
        throw new Error("no runtime");
      });
      await openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog,
        reportError: vi.fn(),
      });
      expect(isSystemFileDialogOpen()).toBe(false);
    });

    it("is true while openPaths takes the request, and false while the request runs (ADR 073)", async () => {
      // The quit guard takes the request in the call of `openPaths`, so a reader of the count
      // sees the dialog or the flow of the guard, with no moment between them.
      const work = pendingDialog();
      let openAtHandoff: boolean | null = null;
      const openPaths = vi.fn((_paths: readonly string[]): Promise<unknown> => {
        openAtHandoff = isSystemFileDialogOpen();
        return work.openDialog() as Promise<unknown>;
      });
      const closes: boolean[] = [];
      const unsubscribe = subscribeSystemFileDialog(() => {
        closes.push(isSystemFileDialogOpen());
      });
      try {
        const running = openMediaFileDialog({
          filterName: defaultFilterName,
          openDialog: vi.fn().mockResolvedValue(["/p/cut.qcproj"]),
          openPaths,
        });
        await vi.waitFor(() => {
          expect(openPaths).toHaveBeenCalledTimes(1);
        });
        expect(openAtHandoff).toBe(true);
        await vi.waitFor(() => {
          expect(isSystemFileDialogOpen()).toBe(false);
        });
        // The count ended after the handoff, and the request still runs.
        expect(closes).toEqual([true, false]);
        let ended = false;
        void running.then(() => {
          ended = true;
        });
        await Promise.resolve();
        expect(ended).toBe(false);
        work.resolve(null);
        await running;
      } finally {
        unsubscribe();
      }
    });

    it("passes on a request that rejects, and reports no dialog error", async () => {
      const reportError = vi.fn();
      await expect(
        openMediaFileDialog({
          filterName: defaultFilterName,
          openDialog: vi.fn().mockResolvedValue("/media/clip.mp4"),
          openPaths: () => Promise.reject(new Error("request failed")),
          reportError,
        }),
      ).rejects.toThrow("request failed");
      expect(reportError).not.toHaveBeenCalled();
      expect(isSystemFileDialogOpen()).toBe(false);
    });

    it("stays true until the last of two open dialogs closes", async () => {
      const first = pendingDialog();
      const second = pendingDialog();
      const firstRun = openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: first.openDialog,
      });
      const secondRun = openMediaFileDialog({
        filterName: defaultFilterName,
        openDialog: second.openDialog,
      });

      first.resolve(null);
      await firstRun;
      expect(isSystemFileDialogOpen()).toBe(true);
      second.resolve(null);
      await secondRun;
      expect(isSystemFileDialogOpen()).toBe(false);
    });
  });
});
