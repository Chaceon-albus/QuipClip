import { describe, expect, it } from "vitest";

import {
  errorNoticeKey,
  presentExportError,
  presentExportErrorRecovery,
  presentExportOutcome,
  showsOutcomeNotice,
  type ExportErrorRecovery,
} from "./exportErrorPresenter";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n";
import {
  BACKEND_EXPORT_ERROR_CODES,
  EXPORT_ERROR_CODES,
  FRONTEND_EXPORT_ERROR_CODES,
  ExportError,
  type ExportErrorCode,
} from "@/features/export/types";
import { SETTINGS_SECTIONS } from "@/features/settings/panelStore";

/**
 * Resolves a dotted translation key path (e.g. "exportError.outputNotWritable") against a nested
 * catalog object, mirroring how i18next walks a namespaced key.
 */
function resolveCatalogKey(catalog: unknown, key: string): unknown {
  return key.split(".").reduce<unknown>((node, segment) => {
    if (node !== null && typeof node === "object" && segment in node) {
      return (node as Record<string, unknown>)[segment];
    }
    return undefined;
  }, catalog);
}

describe("presentExportError", () => {
  it("returns null when there is no error", () => {
    expect(presentExportError(null)).toBeNull();
  });

  it.each(EXPORT_ERROR_CODES)(
    "maps code '%s' to a key that exists in the English catalog",
    (code: ExportErrorCode) => {
      const error = new ExportError({ code });

      const view = presentExportError(error);

      expect(view).toStrictEqual({ key: `exportError.${code}` });

      const resolved = resolveCatalogKey(en, view!.key);
      expect(typeof resolved).toBe("string");
      expect((resolved as string).trim().length).toBeGreaterThan(0);
    },
  );

  it.each(EXPORT_ERROR_CODES)(
    "maps code '%s' to a key that exists in the Simplified Chinese catalog",
    (code: ExportErrorCode) => {
      const error = new ExportError({ code });

      const view = presentExportError(error);

      expect(view).toStrictEqual({ key: `exportError.${code}` });

      const resolved = resolveCatalogKey(zhCN, view!.key);
      expect(typeof resolved).toBe("string");
      expect((resolved as string).trim().length).toBeGreaterThan(0);
    },
  );

  // The count is derived, never typed: the backend vocabulary grows, and a literal number here
  // would fail on the next code added even though nothing is wrong. What must hold is the
  // relationship -- every backend code, every frontend code, and the single "unknown" fallback --
  // so that the two loops above cover the whole vocabulary.
  it("covers the backend codes plus the frontend codes plus the unknown fallback", () => {
    expect(EXPORT_ERROR_CODES.length).toBe(
      BACKEND_EXPORT_ERROR_CODES.length + FRONTEND_EXPORT_ERROR_CODES.length + 1,
    );
  });

  it("names the limit that the OPEN step computed for tooManySegments", () => {
    const view = presentExportError(
      new ExportError({ code: "tooManySegments", pieceLimit: 256 }),
    );

    expect(view).toStrictEqual({
      key: "exportError.tooManySegmentsLimit",
      values: { limit: 256 },
    });
    for (const catalog of [en, zhCN]) {
      expect(resolveCatalogKey(catalog, view!.key)).toEqual(
        expect.stringContaining("{{limit}}"),
      );
    }
  });

  it("names the limit of sources for tooManySources when the frontend sets one", () => {
    const view = presentExportError(
      new ExportError({ code: "tooManySources", sourceLimit: 83 }),
    );

    expect(view).toStrictEqual({
      key: "exportError.tooManySourcesLimit",
      values: { limit: 83 },
    });
    for (const catalog of [en, zhCN]) {
      expect(resolveCatalogKey(catalog, view!.key)).toEqual(
        expect.stringContaining("{{limit}}"),
      );
    }
    // The backend sends no limit, and its refusal takes the message of its code.
    expect(
      presentExportError(new ExportError({ code: "tooManySources" })),
    ).toStrictEqual({
      key: "exportError.tooManySources",
    });
  });

  it("names the limit of runs for piecesOutOfOrder when the frontend sets one", () => {
    const view = presentExportError(
      new ExportError({ code: "piecesOutOfOrder", inputLimit: 83 }),
    );

    expect(view).toStrictEqual({
      key: "exportError.piecesOutOfOrderLimit",
      values: { limit: 83 },
    });
    for (const catalog of [en, zhCN]) {
      expect(resolveCatalogKey(catalog, view!.key)).toEqual(
        expect.stringContaining("{{limit}}"),
      );
    }
    // The backend sends no limit, and its refusal takes the message of its code.
    expect(
      presentExportError(new ExportError({ code: "piecesOutOfOrder" })),
    ).toStrictEqual({
      key: "exportError.piecesOutOfOrder",
    });
  });

  it("falls back to exportError.unknown for a code absent from the catalog", () => {
    const error = new ExportError({
      code: "notARealCode" as unknown as ExportErrorCode,
    });

    const view = presentExportError(error);

    expect(view).toStrictEqual({ key: "exportError.unknown" });
  });

  it("does not attach a values object for any code, since no catalog message declares a placeholder", () => {
    const error = new ExportError({
      code: "ffmpegProcessFailed",
      detail: "hardware encoder crashed",
      exitCode: 1,
      encoder: "h264_nvenc",
    });

    const view = presentExportError(error);

    expect(view).toStrictEqual({ key: "exportError.ffmpegProcessFailed" });
    expect(view).not.toHaveProperty("values");
  });
});

describe("presentExportOutcome", () => {
  it("presents a canceled export as a neutral status with the canceled status text", () => {
    const outcome = presentExportOutcome({
      status: "canceled",
      error: new ExportError({ code: "canceled" }),
      tracking: false,
    });

    expect(outcome).toStrictEqual({
      kind: "canceled",
      tone: "neutral",
      role: "status",
      message: { key: "export.status.canceled" },
      detail: null,
      recovery: null,
    });
  });

  it("drops a diagnostic that a canceled export carries", () => {
    const outcome = presentExportOutcome({
      status: "canceled",
      error: new ExportError({ code: "canceled", detail: "process killed" }),
      tracking: false,
    });

    expect(outcome.kind).toBe("canceled");
    expect(outcome.detail).toBeNull();
  });

  it("presents a canceled status with no error as canceled", () => {
    expect(
      presentExportOutcome({ status: "canceled", error: null, tracking: false }).kind,
    ).toBe("canceled");
  });

  it("presents a canceled code as canceled even in the failed status", () => {
    const outcome = presentExportOutcome({
      status: "failed",
      error: new ExportError({ code: "canceled" }),
      tracking: false,
    });

    expect(outcome.kind).toBe("canceled");
    expect(outcome.tone).toBe("neutral");
  });

  it("presents a failed export as a destructive alert with its error key and diagnostic", () => {
    const outcome = presentExportOutcome({
      status: "failed",
      error: new ExportError({
        code: "ffmpegProcessFailed",
        detail: "Conversion failed!",
      }),
      tracking: false,
    });

    expect(outcome).toStrictEqual({
      kind: "failed",
      tone: "destructive",
      role: "alert",
      message: { key: "exportError.ffmpegProcessFailed" },
      detail: "Conversion failed!",
      recovery: { kind: "backToSetup" },
    });
  });

  it("gives a failed export with no diagnostic a null detail", () => {
    const withoutDetail = presentExportOutcome({
      status: "failed",
      error: new ExportError({ code: "outputRenameFailed" }),
      tracking: false,
    });
    const emptyDetail = presentExportOutcome({
      status: "failed",
      error: new ExportError({ code: "outputRenameFailed", detail: "" }),
      tracking: false,
    });

    expect(withoutDetail.detail).toBeNull();
    expect(emptyDetail.detail).toBeNull();
  });

  it("hides the source id that a source revision mismatch carries as its detail", () => {
    // The id names the source in the request (ADR 053). It is for the log, not for the user.
    const outcome = presentExportOutcome({
      status: "failed",
      error: new ExportError({ code: "sourceRevisionMismatch", detail: "source-2" }),
      tracking: false,
    });

    expect(outcome.detail).toBeNull();
    expect(outcome.message).toStrictEqual({
      key: "exportError.sourceRevisionMismatch",
    });
  });

  it("falls back to exportError.unknown for a failed status with no error", () => {
    expect(
      presentExportOutcome({ status: "failed", error: null, tracking: false }),
    ).toStrictEqual({
      kind: "failed",
      tone: "destructive",
      role: "alert",
      message: { key: "exportError.unknown" },
      detail: null,
      recovery: { kind: "backToSetup" },
    });
  });

  it("presents every code but canceled as a failure", () => {
    for (const code of EXPORT_ERROR_CODES) {
      if (code === "canceled") {
        continue;
      }
      const outcome = presentExportOutcome({
        status: "failed",
        error: new ExportError({ code }),
        tracking: false,
      });
      expect(outcome.kind).toBe("failed");
      expect(outcome.tone).toBe("destructive");
      expect(outcome.message.key).toBe(`exportError.${code}`);
      expect(outcome.recovery).toStrictEqual(
        presentExportErrorRecovery(new ExportError({ code })),
      );
    }
  });

  it("offers no recovery for a canceled export, whatever the status", () => {
    expect(
      presentExportOutcome({ status: "canceled", error: null, tracking: false })
        .recovery,
    ).toBeNull();
    expect(
      presentExportOutcome({
        status: "failed",
        error: new ExportError({ code: "canceled" }),
        tracking: false,
      }).recovery,
    ).toBeNull();
  });

  it("uses a canceled status text that exists in both catalogs", () => {
    const outcome = presentExportOutcome({
      status: "canceled",
      error: null,
      tracking: false,
    });

    for (const catalog of [en, zhCN]) {
      const resolved = resolveCatalogKey(catalog, outcome.message.key);
      expect(typeof resolved).toBe("string");
      expect((resolved as string).trim().length).toBeGreaterThan(0);
    }
  });

  describe("a failed status that the store still tracks", () => {
    it("presents a failed Stop request as a warning that the export continues", () => {
      // A Stop request that the IPC layer rejects gives `unknown` with its text as detail.
      const outcome = presentExportOutcome({
        status: "failed",
        error: new ExportError({ code: "unknown", detail: "IPC closed" }),
        tracking: true,
      });

      expect(outcome).toStrictEqual({
        kind: "stopFailed",
        tone: "warning",
        role: "alert",
        message: { key: "export.status.stopFailed" },
        detail: "IPC closed",
        recovery: null,
      });
    });

    it("offers no recovery and names no ended export, whatever the code", () => {
      for (const code of EXPORT_ERROR_CODES) {
        const outcome = presentExportOutcome({
          status: "failed",
          error: new ExportError({ code }),
          tracking: true,
        });
        expect(outcome.kind).toBe("stopFailed");
        expect(outcome.recovery).toBeNull();
        expect(outcome.detail).toBeNull();
      }
    });

    it("keeps the result of a run that ended once the store stops tracking it", () => {
      const error = new ExportError({ code: "ffmpegProcessFailed" });

      expect(
        presentExportOutcome({ status: "failed", error, tracking: false }).kind,
      ).toBe("failed");
      // `canceled` is never live, so the tracking does not change it.
      expect(
        presentExportOutcome({ status: "canceled", error: null, tracking: true }).kind,
      ).toBe("canceled");
    });

    it("uses a text that exists in both catalogs", () => {
      const outcome = presentExportOutcome({
        status: "failed",
        error: null,
        tracking: true,
      });

      for (const catalog of [en, zhCN]) {
        const resolved = resolveCatalogKey(catalog, outcome.message.key);
        expect(typeof resolved).toBe("string");
        expect((resolved as string).trim().length).toBeGreaterThan(0);
      }
    });
  });
});

const OPEN_FFMPEG: ExportErrorRecovery = { kind: "openSettings", section: "ffmpeg" };
const OPEN_PRESETS: ExportErrorRecovery = { kind: "openSettings", section: "presets" };
const BACK: ExportErrorRecovery = { kind: "backToSetup" };

/**
 * The expected recovery of every code, written out here rather than read from the module, so
 * a change to the mapping must change this table too. The `Record` type makes a code added
 * to `EXPORT_ERROR_CODES` a type error here until the table names it.
 */
const EXPECTED_RECOVERY: Record<ExportErrorCode, ExportErrorRecovery> = {
  appDataUnavailable: null,
  invalidPreset: OPEN_PRESETS,
  presetNotFound: OPEN_PRESETS,
  // Another gain, or the Adjust switch off, can succeed (ADR 061).
  invalidAudioGain: BACK,
  // An export of the video only reads no audio track, and a new import has no override (ADR 070).
  audioStreamChanged: BACK,
  // The open step offers Re-import when the file also has another revision (ADR 109).
  sourceKindChanged: BACK,
  ffmpegPairMissing: OPEN_FFMPEG,
  ffprobeSpawnFailed: OPEN_FFMPEG,
  ffprobeProcessFailed: null,
  ffprobeParseFailed: null,
  ffprobeTimedOut: BACK,
  // A share that stopped answering during preparation can answer again.
  preparationTimedOut: BACK,
  noSegments: null,
  selectedSegmentsChanged: null,
  tooManySegments: null,
  // The segments must come nearer to the order of their source on the timeline.
  piecesOutOfOrder: null,
  tooManySources: null,
  invalidSources: null,
  invalidSegmentCount: null,
  invalidSegment: null,
  sourcePathInvalid: null,
  sourceNotFound: null,
  sourceNotFile: null,
  sourceRevisionMismatch: BACK,
  outputPathInvalid: BACK,
  outputDirectoryMissing: BACK,
  outputEqualsSource: BACK,
  outputNotWritable: BACK,
  outputReadOnly: BACK,
  sourceFrameRateUnknown: null,
  sourceAudioRateUnknown: null,
  // Another stream choice in the setup step can export the same source.
  sourceHasNoAudio: BACK,
  // A video-only export needs no fill, and a nearer In point needs a shorter one.
  audioGapTooLong: BACK,
  encoderUnavailable: OPEN_FFMPEG,
  ffmpegSpawnFailed: OPEN_FFMPEG,
  ffmpegProcessFailed: BACK,
  frameCountMismatch: BACK,
  audioDurationMismatch: BACK,
  outputStreamsMismatch: BACK,
  outputRenameFailed: BACK,
  canceled: null,
  commandExecutionFailed: BACK,
  exportQueueClosed: null,
  workDirectoryUnavailable: null,
  // An older FFmpeg must be replaced, in the FFmpeg section.
  graphFileUnsupported: OPEN_FFMPEG,
  audioFormatChangeUnsupported: OPEN_FFMPEG,
  // One export for each segment can succeed, and the timeline gives them.
  pictureFormatChangeUnsupported: null,
  dialogFailed: BACK,
  outputAlreadyQueued: BACK,
  sourceRevisionChanged: null,
  unknown: BACK,
};

describe("presentExportErrorRecovery", () => {
  it.each(EXPORT_ERROR_CODES)(
    "maps code '%s' to its recovery",
    (code: ExportErrorCode) => {
      expect(presentExportErrorRecovery(new ExportError({ code }))).toStrictEqual(
        EXPECTED_RECOVERY[code],
      );
    },
  );

  it("names every code in the expected table, and no other key", () => {
    expect(Object.keys(EXPECTED_RECOVERY).sort()).toStrictEqual(
      [...EXPORT_ERROR_CODES].sort(),
    );
  });

  it("opens a settings section that the Settings window has", () => {
    for (const code of EXPORT_ERROR_CODES) {
      const recovery = presentExportErrorRecovery(new ExportError({ code }));
      if (recovery?.kind === "openSettings") {
        expect(SETTINGS_SECTIONS).toContain(recovery.section);
      }
    }
  });

  it("opens the FFmpeg section for the executable and encoder codes", () => {
    for (const code of [
      "ffmpegPairMissing",
      "ffprobeSpawnFailed",
      "ffmpegSpawnFailed",
      "encoderUnavailable",
      "graphFileUnsupported",
      "audioFormatChangeUnsupported",
    ] as const) {
      expect(presentExportErrorRecovery(new ExportError({ code }))).toStrictEqual(
        OPEN_FFMPEG,
      );
    }
  });

  it("opens the Presets section for the preset codes", () => {
    for (const code of ["presetNotFound", "invalidPreset"] as const) {
      expect(presentExportErrorRecovery(new ExportError({ code }))).toStrictEqual(
        OPEN_PRESETS,
      );
    }
  });

  it("goes back to the setup step for the output and process codes", () => {
    for (const code of [
      "outputPathInvalid",
      "outputDirectoryMissing",
      "outputEqualsSource",
      "outputNotWritable",
      "outputReadOnly",
      "outputRenameFailed",
      "ffmpegProcessFailed",
      "frameCountMismatch",
      "dialogFailed",
    ] as const) {
      expect(presentExportErrorRecovery(new ExportError({ code }))).toStrictEqual(BACK);
    }
  });

  it("offers nothing for a stop, or for the confirmation with its own actions", () => {
    expect(
      presentExportErrorRecovery(new ExportError({ code: "canceled" })),
    ).toBeNull();
    expect(
      presentExportErrorRecovery(new ExportError({ code: "sourceRevisionChanged" })),
    ).toBeNull();
  });

  it("gives an absent error the recovery of the unknown code", () => {
    expect(presentExportErrorRecovery(null)).toStrictEqual(BACK);
  });

  it("gives a code absent from the catalog the recovery of the unknown code", () => {
    const error = new ExportError({
      code: "notARealCode" as unknown as ExportErrorCode,
    });

    expect(presentExportErrorRecovery(error)).toStrictEqual(BACK);
  });
});

describe("showsOutcomeNotice", () => {
  const stopFailed = presentExportOutcome({
    status: "failed",
    error: new ExportError({ code: "unknown" }),
    tracking: true,
  });

  it("hides the notice of a failed Stop while the next Stop request is outstanding", () => {
    // The Stop button says "Stopping…", and "could not stop" beside it would contradict it.
    expect(showsOutcomeNotice(stopFailed, true)).toBe(false);
    expect(showsOutcomeNotice(stopFailed, false)).toBe(true);
  });

  it("always shows the notice of a failure or a stop that ended the run", () => {
    const failed = presentExportOutcome({
      status: "failed",
      error: new ExportError({ code: "ffmpegProcessFailed" }),
      tracking: false,
    });
    const canceled = presentExportOutcome({
      status: "canceled",
      error: null,
      tracking: false,
    });
    for (const cancelRequested of [false, true]) {
      expect(showsOutcomeNotice(failed, cancelRequested)).toBe(true);
      expect(showsOutcomeNotice(canceled, cancelRequested)).toBe(true);
    }
  });
});

describe("errorNoticeKey", () => {
  it("gives one key for one error instance", () => {
    const error = new ExportError({ code: "unknown", detail: "IPC closed" });
    expect(errorNoticeKey(error)).toBe(errorNoticeKey(error));
  });

  it("gives a new key for another instance with the same code and text", () => {
    // A second failed Stop mounts a new alert, so a screen reader announces it.
    const first = new ExportError({ code: "unknown", detail: "IPC closed" });
    const second = new ExportError({ code: "unknown", detail: "IPC closed" });
    expect(errorNoticeKey(second)).not.toBe(errorNoticeKey(first));
  });

  it("gives a fixed key for no error", () => {
    expect(errorNoticeKey(null)).toBe(errorNoticeKey(null));
    expect(errorNoticeKey(null)).not.toBe(
      errorNoticeKey(new ExportError({ code: "unknown" })),
    );
  });
});
