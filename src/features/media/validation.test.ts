import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  BACKEND_IMPORT_MEDIA_ERROR_CODES,
  FRONTEND_IMPORT_MEDIA_ERROR_CODES,
  IMPORT_MEDIA_ERROR_CODES,
  ImportMediaError,
  type BackendImportMediaErrorCode,
  type ImportMediaResult,
} from "./types";
import {
  I32_MAX,
  I32_MIN,
  isAudioProbe,
  isBackendImportMediaErrorCode,
  isI32,
  isImportMediaErrorCode,
  isListedAudioStream,
  isMediaProbe,
  isNonNegativeRational,
  isNonNegativeU32,
  isPositiveRational,
  isPositiveU32,
  isSignedRational,
  normalizeImportMediaError,
  U32_MAX,
  validateImportMediaResult,
  validateSourceRevision,
} from "./validation";
import type { FrameCount, Pts, TickCount } from "@/types/project";

function createValidProbe(): ImportMediaResult["probe"] {
  return {
    formatNames: ["mov", "mp4", "m4a"],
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
    avgFrameRate: { n: 30000, d: 1001 },
    rFrameRate: { n: 30000, d: 1001 },
    reportedFrameCount: "300" as FrameCount,
    sampleAspectRatio: { n: 1, d: 1 },
    rotation: 90,
    videoEndPts: "900000" as Pts,
    audio: {
      index: 0,
      codec: "aac",
      sampleRate: 48000,
      channels: 2,
    },
    audioStreams: [
      {
        index: 0,
        codec: "aac",
        sampleRate: 48000,
        channels: 2,
        default: true,
        language: null,
        title: null,
      },
    ],
  };
}

/** The probe of an M4A file, as the backend sends it. */
function createAudioSourceProbe(): ImportMediaResult["probe"] {
  return {
    ...createValidProbe(),
    audioOnly: true,
    videoCodec: "",
    videoProfile: null,
    pixelFormat: null,
    bitDepth: null,
    width: 0,
    height: 0,
    videoTimeBase: { n: 1, d: 44_100 },
    videoStartPts: "0" as Pts,
    videoDurationTicks: "441000" as TickCount,
    videoEndPts: "441000" as Pts,
    avgFrameRate: null,
    rFrameRate: null,
    reportedFrameCount: null,
    sampleAspectRatio: null,
    rotation: 0,
  };
}

function createValidImportResult(
  overrides: Partial<ImportMediaResult> = {},
): ImportMediaResult {
  return {
    path: "/Users/test/Videos/clip.mp4",
    fileName: "clip.mp4",
    size: 10485760,
    mtime: 1724976000,
    probe: createValidProbe(),
    ...overrides,
  };
}

/**
 * Reads the wire strings of every `ImportMediaErrorCode` out of the Rust source.
 *
 * `BACKEND_IMPORT_MEDIA_ERROR_CODES` and the Rust enum are two independent hand-written lists
 * that must name the same set, and until this test existed nothing compared them: a code added
 * on one side reached the user as the generic "unknown" message, which is the opposite of why a
 * stable code crosses the boundary at all (ADR 011).
 *
 * The enum carries `#[serde(rename_all = "camelCase")]`, so the wire string of a variant is its
 * name with the first letter lowered. That attribute is asserted rather than assumed, because
 * dropping it would silently change every string on the wire.
 */
const IMPORT_MEDIA_ENUM_PATTERN =
  /#\[serde\(rename_all = "camelCase"\)\]\npub enum ImportMediaErrorCode \{\n([\s\S]*?)\n\}\n/;

function readRustImportMediaErrorCodes(): string[] {
  const source = readFileSync(
    fileURLToPath(new URL("../../../src-tauri/src/commands/media.rs", import.meta.url)),
    "utf8",
  );

  const declaration = IMPORT_MEDIA_ENUM_PATTERN.exec(source);
  expect(declaration).not.toBeNull();

  const variants = declaration![1].matchAll(/^ {4}([A-Z][A-Za-z0-9]*),$/gm);
  return Array.from(variants, (match) => match[1][0].toLowerCase() + match[1].slice(1));
}

describe("Media Validation & Normalization", () => {
  describe("Rust vocabulary parity", () => {
    it("names exactly the codes the Rust import_media vocabulary emits", () => {
      const rustCodes = readRustImportMediaErrorCodes();

      // Guards the parse itself: a moved or renamed Rust file would otherwise read as an
      // empty vocabulary and pass the comparison below.
      expect(rustCodes.length).toBeGreaterThan(10);
      expect(new Set(rustCodes).size).toBe(rustCodes.length);

      expect([...BACKEND_IMPORT_MEDIA_ERROR_CODES].sort()).toEqual(
        [...rustCodes].sort(),
      );
    });
  });

  describe("Type Guards & Helpers", () => {
    it("recognizes all valid backend error codes", () => {
      for (const code of BACKEND_IMPORT_MEDIA_ERROR_CODES) {
        expect(isBackendImportMediaErrorCode(code)).toBe(true);
        expect(isImportMediaErrorCode(code)).toBe(true);
      }
    });

    it("recognizes all valid frontend error codes", () => {
      for (const code of FRONTEND_IMPORT_MEDIA_ERROR_CODES) {
        expect(isBackendImportMediaErrorCode(code)).toBe(false);
        expect(isImportMediaErrorCode(code)).toBe(true);
      }
    });

    it("recognizes the complete error code set including 'unknown'", () => {
      for (const code of IMPORT_MEDIA_ERROR_CODES) {
        expect(isImportMediaErrorCode(code)).toBe(true);
      }
      expect(isBackendImportMediaErrorCode("unknown")).toBe(false);
      expect(isImportMediaErrorCode("unknown")).toBe(true);
    });

    it("rejects non-string and unknown error code values", () => {
      expect(isBackendImportMediaErrorCode("notARealCode")).toBe(false);
      expect(isImportMediaErrorCode("notARealCode")).toBe(false);
      expect(isBackendImportMediaErrorCode(123)).toBe(false);
      expect(isBackendImportMediaErrorCode(null)).toBe(false);
      expect(isBackendImportMediaErrorCode(undefined)).toBe(false);
      expect(isBackendImportMediaErrorCode({})).toBe(false);
    });

    describe("isPositiveU32", () => {
      it("accepts valid positive u32 boundaries", () => {
        expect(isPositiveU32(1)).toBe(true);
        expect(isPositiveU32(1920)).toBe(true);
        expect(isPositiveU32(U32_MAX)).toBe(true);
      });

      it("rejects zero, negative numbers, over-bound numbers, floats, and non-numbers", () => {
        expect(isPositiveU32(0)).toBe(false);
        expect(isPositiveU32(-1)).toBe(false);
        expect(isPositiveU32(U32_MAX + 1)).toBe(false);
        expect(isPositiveU32(1.5)).toBe(false);
        expect(isPositiveU32(NaN)).toBe(false);
        expect(isPositiveU32(Infinity)).toBe(false);
        expect(isPositiveU32("1920")).toBe(false);
      });
    });

    describe("isNonNegativeU32", () => {
      it("accepts zero and positive u32 boundaries", () => {
        expect(isNonNegativeU32(0)).toBe(true);
        expect(isNonNegativeU32(1)).toBe(true);
        expect(isNonNegativeU32(U32_MAX)).toBe(true);
      });

      it("rejects negative numbers and values over u32", () => {
        expect(isNonNegativeU32(-1)).toBe(false);
        expect(isNonNegativeU32(U32_MAX + 1)).toBe(false);
      });
    });

    describe("isI32", () => {
      it("accepts valid signed i32 boundaries", () => {
        expect(isI32(I32_MIN)).toBe(true);
        expect(isI32(-2_147_483_648)).toBe(true);
        expect(isI32(I32_MAX)).toBe(true);
        expect(isI32(2_147_483_647)).toBe(true);
        expect(isI32(0)).toBe(true);
        expect(isI32(-1)).toBe(true);
        expect(isI32(1)).toBe(true);
      });

      it("rejects under-bound, over-bound, float, and non-numeric values", () => {
        expect(isI32(I32_MIN - 1)).toBe(false);
        expect(isI32(I32_MAX + 1)).toBe(false);
        expect(isI32(Number.MAX_SAFE_INTEGER)).toBe(false);
        expect(isI32(1.5)).toBe(false);
        expect(isI32(NaN)).toBe(false);
        expect(isI32(Infinity)).toBe(false);
        expect(isI32("0")).toBe(false);
      });
    });

    describe("Rational Validation Helpers", () => {
      describe("isSignedRational", () => {
        it("accepts safe integer numerators with positive denominators", () => {
          expect(isSignedRational({ n: -30, d: 1 })).toBe(true);
          expect(isSignedRational({ n: 0, d: 1 })).toBe(true);
          expect(isSignedRational({ n: 30, d: 1 })).toBe(true);
          expect(isSignedRational({ n: 30000, d: 1001 })).toBe(true);
        });

        it("rejects zero or negative denominators, floats, and unsafe integers", () => {
          expect(isSignedRational({ n: 1, d: 0 })).toBe(false);
          expect(isSignedRational({ n: 1, d: -1 })).toBe(false);
          expect(isSignedRational({ n: 1.5, d: 1 })).toBe(false);
          expect(isSignedRational(null)).toBe(false);
        });
      });

      describe("isPositiveRational", () => {
        it("accepts strictly positive numerators with positive denominators", () => {
          expect(isPositiveRational({ n: 1, d: 1 })).toBe(true);
          expect(isPositiveRational({ n: 30000, d: 1001 })).toBe(true);
        });

        it("rejects zero and negative numerators", () => {
          expect(isPositiveRational({ n: 0, d: 1 })).toBe(false);
          expect(isPositiveRational({ n: -1, d: 1 })).toBe(false);
        });
      });

      describe("isNonNegativeRational", () => {
        it("accepts zero numerator and positive numerator", () => {
          expect(isNonNegativeRational({ n: 0, d: 1 })).toBe(true);
          expect(isNonNegativeRational({ n: 10, d: 1 })).toBe(true);
        });

        it("rejects negative numerator", () => {
          expect(isNonNegativeRational({ n: -1, d: 1 })).toBe(false);
        });
      });
    });
  });

  describe("normalizeImportMediaError", () => {
    it("returns the exact same instance if already an ImportMediaError", () => {
      const err = new ImportMediaError({
        code: "invalidPath",
        detail: "bad path",
      });
      expect(normalizeImportMediaError(err)).toBe(err);
    });

    describe.each(BACKEND_IMPORT_MEDIA_ERROR_CODES)(
      "backend error code: %s",
      (code: BackendImportMediaErrorCode) => {
        it(`normalizes error with code ${code}`, () => {
          const raw = { code };
          const normalized = normalizeImportMediaError(raw);
          expect(normalized).toBeInstanceOf(ImportMediaError);
          expect(normalized.code).toBe(code);
          expect(normalized.detail).toBeUndefined();
          expect(normalized.exitCode).toBeUndefined();
        });

        it(`normalizes error with code ${code} and detail`, () => {
          const raw = { code, detail: "Specific diagnostic detail" };
          const normalized = normalizeImportMediaError(raw);
          expect(normalized.code).toBe(code);
          expect(normalized.detail).toBe("Specific diagnostic detail");
          expect(normalized.exitCode).toBeUndefined();
        });

        it(`normalizes error with code ${code}, detail, and exitCode`, () => {
          const raw = {
            code,
            detail: "Process failed",
            exitCode: 1,
          };
          const normalized = normalizeImportMediaError(raw);
          expect(normalized.code).toBe(code);
          expect(normalized.detail).toBe("Process failed");
          expect(normalized.exitCode).toBe(1);
        });
      },
    );

    it("normalizes unrecognized code to 'unknown'", () => {
      const raw = { code: "unexpectedErrorCode", detail: "Internal error" };
      const normalized = normalizeImportMediaError(raw);
      expect(normalized.code).toBe("unknown");
      expect(normalized.detail).toBe("Internal error");
    });

    it("preserves exitCode ONLY when within Rust i32 bounds", () => {
      expect(
        normalizeImportMediaError({
          code: "ffprobeProcessFailed",
          exitCode: 0,
        }).exitCode,
      ).toBe(0);

      expect(
        normalizeImportMediaError({
          code: "ffprobeProcessFailed",
          exitCode: I32_MAX,
        }).exitCode,
      ).toBe(2_147_483_647);

      expect(
        normalizeImportMediaError({
          code: "ffprobeProcessFailed",
          exitCode: I32_MAX + 1,
        }).exitCode,
      ).toBeUndefined();
    });

    it("normalizes Error instances to code 'unknown' with detail undefined", () => {
      const err = new Error("Connection failed");
      const normalized = normalizeImportMediaError(err);
      expect(normalized.code).toBe("unknown");
      expect(normalized.detail).toBeUndefined();
    });

    it("normalizes plain string errors to code 'unknown' with string as detail", () => {
      const normalized = normalizeImportMediaError("Failed to invoke");
      expect(normalized.code).toBe("unknown");
      expect(normalized.detail).toBe("Failed to invoke");
    });
  });

  describe("isAudioProbe", () => {
    it("validates audio stream probe fields", () => {
      expect(
        isAudioProbe({
          index: 0,
          codec: "aac",
          sampleRate: 48000,
          channels: 2,
        }),
      ).toBe(true);

      expect(
        isAudioProbe({
          index: 1,
          codec: null,
          sampleRate: null,
          channels: null,
        }),
      ).toBe(true);

      expect(
        isAudioProbe({
          index: -1,
          codec: "aac",
          sampleRate: 48000,
          channels: 2,
        }),
      ).toBe(false);

      expect(
        isAudioProbe({
          codec: "aac",
          sampleRate: 48000,
          channels: 2,
        }),
      ).toBe(false);

      expect(
        isAudioProbe({
          index: 0,
          codec: 123,
          sampleRate: 48000,
          channels: 2,
        }),
      ).toBe(false);
    });
  });

  describe("isListedAudioStream", () => {
    const valid = {
      index: 3,
      codec: "opus",
      sampleRate: 48000,
      channels: 1,
      default: true,
      language: "eng",
      title: "Microphone",
    };

    it("accepts an entry with every field, and with every nullable field null", () => {
      expect(isListedAudioStream(valid)).toBe(true);
      expect(
        isListedAudioStream({
          ...valid,
          codec: null,
          sampleRate: null,
          channels: null,
          language: null,
          title: null,
        }),
      ).toBe(true);
    });

    it("refuses an entry with a field of the wrong shape or a missing field", () => {
      const malformed: Record<string, unknown>[] = [
        { ...valid, index: -1 },
        { ...valid, index: 1.5 },
        { ...valid, index: U32_MAX + 1 },
        { ...valid, codec: 1 },
        { ...valid, sampleRate: 0 },
        { ...valid, channels: 0 },
        { ...valid, default: 1 },
        { ...valid, default: null },
        { ...valid, language: 7 },
        { ...valid, title: false },
      ];
      for (const entry of malformed) {
        expect(isListedAudioStream(entry)).toBe(false);
      }
      for (const field of Object.keys(valid)) {
        const without: Record<string, unknown> = { ...valid };
        delete without[field];
        expect(isListedAudioStream(without)).toBe(false);
      }
      expect(isListedAudioStream(null)).toBe(false);
      expect(isListedAudioStream("stream")).toBe(false);
    });
  });

  describe("isMediaProbe audioStreams", () => {
    const entry = (index: number, isDefault: boolean) => ({
      index,
      codec: "aac",
      sampleRate: 48000,
      channels: 2,
      default: isDefault,
      language: null,
      title: null,
    });

    it("accepts a list that holds the preferred stream in any place", () => {
      // The preferred stream is the second audio stream of the file (ADR 070).
      expect(
        isMediaProbe({
          ...createValidProbe(),
          audio: { index: 2, codec: "aac", sampleRate: 48000, channels: 2 },
          audioStreams: [entry(1, false), entry(2, true)],
        }),
      ).toBe(true);
      expect(
        isMediaProbe({ ...createValidProbe(), audio: null, audioStreams: [] }),
      ).toBe(true);
    });

    it("refuses a probe without the list, or with a list that is not an array", () => {
      const without: Record<string, unknown> = { ...createValidProbe() };
      delete without.audioStreams;
      expect(isMediaProbe(without)).toBe(false);
      expect(isMediaProbe({ ...createValidProbe(), audioStreams: null })).toBe(false);
      expect(isMediaProbe({ ...createValidProbe(), audioStreams: {} })).toBe(false);
    });

    it("refuses a list with a malformed entry", () => {
      expect(
        isMediaProbe({
          ...createValidProbe(),
          audioStreams: [entry(0, true), { ...entry(1, false), default: "no" }],
        }),
      ).toBe(false);
    });

    it("refuses a list that does not agree with the preferred stream", () => {
      // The preferred stream is missing from the list.
      expect(
        isMediaProbe({ ...createValidProbe(), audioStreams: [entry(1, false)] }),
      ).toBe(false);
      // A file with no audio lists no audio stream.
      expect(
        isMediaProbe({
          ...createValidProbe(),
          audio: null,
          audioStreams: [entry(0, true)],
        }),
      ).toBe(false);
      // A file with audio lists at least the preferred stream.
      expect(isMediaProbe({ ...createValidProbe(), audioStreams: [] })).toBe(false);
      // No index occurs twice.
      expect(
        isMediaProbe({
          ...createValidProbe(),
          audioStreams: [entry(0, true), entry(0, false)],
        }),
      ).toBe(false);
    });

    it("refuses an import result whose list is malformed", () => {
      expect(() =>
        validateImportMediaResult(
          createValidImportResult({
            probe: {
              ...createValidProbe(),
              audioStreams: [{ ...entry(0, true), index: "0" as unknown as number }],
            },
          }),
        ),
      ).toThrow(TypeError);
    });
  });

  describe("isMediaProbe", () => {
    it("returns true for a valid MediaProbe object", () => {
      expect(isMediaProbe(createValidProbe())).toBe(true);
    });

    it("accepts valid signed rational for formatStartTime", () => {
      expect(
        isMediaProbe({
          ...createValidProbe(),
          formatStartTime: { n: 0, d: 1 },
        }),
      ).toBe(true);

      expect(
        isMediaProbe({
          ...createValidProbe(),
          formatStartTime: { n: -1, d: 2 },
        }),
      ).toBe(true);

      expect(
        isMediaProbe({
          ...createValidProbe(),
          formatStartTime: { n: 498839, d: 50000 },
        }),
      ).toBe(true);
    });

    it("rejects invalid formatStartTime", () => {
      expect(
        isMediaProbe({
          ...createValidProbe(),
          formatStartTime: { n: 1, d: 0 },
        }),
      ).toBe(false);

      expect(
        isMediaProbe({
          ...createValidProbe(),
          formatStartTime: { n: 1.5, d: 1 },
        }),
      ).toBe(false);

      expect(
        isMediaProbe({
          ...createValidProbe(),
          formatStartTime: "0" as unknown as null,
        }),
      ).toBe(false);

      // Rust always serializes the field, as a Rational or as null. An absent key is a payload
      // that did not come from the backend contract.
      const withoutStartTime: Record<string, unknown> = { ...createValidProbe() };
      delete withoutStartTime.formatStartTime;
      expect(isMediaProbe(withoutStartTime)).toBe(false);
    });

    it("accepts a positive sampleAspectRatio or null, and rejects anything else", () => {
      const withRatio = (sampleAspectRatio: unknown) =>
        isMediaProbe({ ...createValidProbe(), sampleAspectRatio });
      expect(withRatio({ n: 64, d: 45 })).toBe(true);
      expect(withRatio({ n: 1, d: 1 })).toBe(true);
      expect(withRatio(null)).toBe(true);
      expect(withRatio({ n: 0, d: 1 })).toBe(false);
      expect(withRatio({ n: -4, d: 3 })).toBe(false);
      expect(withRatio({ n: 4, d: 0 })).toBe(false);
      expect(withRatio({ n: 1.5, d: 1 })).toBe(false);
      expect(withRatio("64:45")).toBe(false);
      expect(withRatio(undefined)).toBe(false);
    });

    it("accepts only the quarter turns 0, 90, 180 and 270 as rotation", () => {
      const withRotation = (rotation: unknown) =>
        isMediaProbe({ ...createValidProbe(), rotation });
      for (const rotation of [0, 90, 180, 270]) {
        expect(withRotation(rotation)).toBe(true);
      }
      for (const rotation of [-90, 45, 360, 90.5, NaN, "90", null, undefined]) {
        expect(withRotation(rotation)).toBe(false);
      }
    });

    it("accepts a canonical PTS string or null as videoEndPts", () => {
      const withEnd = (videoEndPts: unknown) =>
        isMediaProbe({ ...createValidProbe(), videoEndPts });
      expect(withEnd("30720")).toBe(true);
      expect(
        isMediaProbe({
          ...createValidProbe(),
          videoStartPts: "-1024",
          videoEndPts: "-512",
        }),
      ).toBe(true);
      expect(withEnd(null)).toBe(true);
      for (const videoEndPts of ["-0", "007", "1.5", "", 30720, undefined]) {
        expect(withEnd(videoEndPts)).toBe(false);
      }
    });

    it("rejects a videoEndPts that is not after videoStartPts", () => {
      const withRange = (videoStartPts: string | null, videoEndPts: string | null) =>
        isMediaProbe({ ...createValidProbe(), videoStartPts, videoEndPts });
      expect(withRange("0", "1")).toBe(true);
      expect(withRange("-1800", "0")).toBe(true);
      expect(withRange(null, "-5")).toBe(true);
      expect(withRange("100", null)).toBe(true);
      expect(withRange("100", "100")).toBe(false);
      expect(withRange("100", "99")).toBe(false);
      expect(withRange("0", "-1800")).toBe(false);
      // Values past 2^53 compare exactly.
      expect(withRange("9007199254740993", "9007199254740994")).toBe(true);
      expect(withRange("9007199254740993", "9007199254740992")).toBe(false);
      expect(withRange("9223372036854775806", "9223372036854775807")).toBe(true);
    });

    it("accepts an audio source only with audio, no picture and exact times (ADR 109)", () => {
      const probe = createAudioSourceProbe();
      expect(isMediaProbe(probe)).toBe(true);
      expect(isMediaProbe({ ...probe, audioOnly: false })).toBe(false);
      expect(isMediaProbe({ ...createValidProbe(), audioOnly: false })).toBe(true);
      for (const wrong of [
        { audioOnly: "true" },
        { audioOnly: null },
        { width: 1920, height: 1080 },
        { height: 1 },
        { audio: null, audioStreams: [] },
        { videoStartPts: null },
        { videoEndPts: null },
        { videoDurationTicks: null },
        { videoDurationTicks: "0" },
        { videoDurationTicks: "440999" },
        { videoStartPts: "-1" },
        // The player cannot count to a sample that is 2^51 samples from the time 0.
        {
          videoTimeBase: { n: 1, d: 1000 },
          videoStartPts: "50000000000000",
          videoEndPts: "50000000000100",
          videoDurationTicks: "100",
        },
        // It also cannot count 2^49 ticks.
        { videoEndPts: String(2 ** 49), videoDurationTicks: String(2 ** 49) },
      ]) {
        expect(isMediaProbe({ ...probe, ...wrong }), JSON.stringify(wrong)).toBe(false);
      }
    });

    it("returns false for non-objects or malformed structures", () => {
      expect(isMediaProbe(null)).toBe(false);
      expect(isMediaProbe(undefined)).toBe(false);
      expect(isMediaProbe("string")).toBe(false);
      expect(isMediaProbe({})).toBe(false);
    });
  });

  describe("validateImportMediaResult with an audio source (ADR 109)", () => {
    it("gives the source its steps, which the backend does not send", () => {
      const probe = createAudioSourceProbe();
      const result = validateImportMediaResult(createValidImportResult({ probe }));
      expect(result.probe).toEqual({
        ...probe,
        avgFrameRate: { n: 100, d: 1 },
        rFrameRate: { n: 100, d: 1 },
      });
      // An MP3 in an AVI: each tick is a step.
      const timeBase = { n: 1152, d: 44_100 };
      const slow = { ...probe, videoTimeBase: timeBase };
      expect(
        validateImportMediaResult(createValidImportResult({ probe: slow })).probe
          .avgFrameRate,
      ).toEqual({ n: 44_100, d: 1152 });
    });

    it("leaves the rates of a video source alone", () => {
      const probe = { ...createValidProbe(), avgFrameRate: null, rFrameRate: null };
      const result = validateImportMediaResult(createValidImportResult({ probe }));
      expect(result.probe.avgFrameRate).toBeNull();
      expect(result.probe.rFrameRate).toBeNull();
    });
  });

  describe("validateImportMediaResult with source PTS contracts", () => {
    it("accepts a fully populated valid result", () => {
      const valid = createValidImportResult();
      expect(validateImportMediaResult(valid)).toEqual(valid);
    });

    /** An import result of an FLV with `fingerprint`. Only an FLV keeps one (ADR 058). */
    function createFlvImportResult(fingerprint: unknown): Record<string, unknown> {
      return {
        ...createValidImportResult({
          probe: {
            ...createValidProbe(),
            formatNames: ["flv"],
            formatLongName: "FLV (Flash Video)",
          },
        }),
        fingerprint,
      };
    }

    it("keeps a fingerprint of an FLV that fits the size of the revision, as a copy (ADR 072)", () => {
      // The size is 10485760: the fingerprint covers the last 64 KiB in front of it.
      const fingerprint = { start: "10420224", fnv1a64: "9f3c5a7714e0b2d1" };
      const valid = createFlvImportResult(fingerprint);
      const result = validateImportMediaResult(valid);
      expect(result.fingerprint).toEqual(fingerprint);
      expect(result.fingerprint).not.toBe(fingerprint);
      expect(
        "fingerprint" in validateImportMediaResult(createValidImportResult()),
      ).toBe(false);
    });

    it("refuses a fingerprint that is null, malformed, or outside the revision", () => {
      for (const fingerprint of [
        null,
        { start: "10420223", fnv1a64: "9f3c5a7714e0b2d1" },
        { start: "10485760", fnv1a64: "9f3c5a7714e0b2d1" },
        { start: "10420224", fnv1a64: "9F3C5A7714E0B2D1" },
        { start: "010420224", fnv1a64: "9f3c5a7714e0b2d1" },
        { start: 10420224, fnv1a64: "9f3c5a7714e0b2d1" },
      ]) {
        expect(() =>
          validateImportMediaResult(createFlvImportResult(fingerprint)),
        ).toThrow(TypeError);
      }
    });

    it("refuses a fingerprint when the probe does not name flv", () => {
      const payload: Record<string, unknown> = {
        ...createValidImportResult(),
        fingerprint: { start: "10420224", fnv1a64: "9f3c5a7714e0b2d1" },
      };
      expect(() => validateImportMediaResult(payload)).toThrow(TypeError);
    });

    it("keeps the mark of an MP4 whose picture changes, and refuses another type", () => {
      const marked = { ...createValidImportResult(), changesPicture: true };
      expect(validateImportMediaResult(marked).changesPicture).toBe(true);
      expect(
        validateImportMediaResult(createValidImportResult()).changesPicture,
      ).toBeUndefined();
      for (const changesPicture of [null, "true", 1]) {
        const payload = { ...createValidImportResult(), changesPicture };
        expect(() => validateImportMediaResult(payload)).toThrow(TypeError);
      }
    });

    it("keeps the time of the first picture of a cut MP4, and refuses another value", () => {
      for (const firstPictureTime of [
        { n: 2, d: 125 },
        { n: 0, d: 1 },
      ]) {
        const cut = { ...createValidImportResult(), firstPictureTime };
        expect(validateImportMediaResult(cut).firstPictureTime).toEqual(
          firstPictureTime,
        );
      }
      expect(
        validateImportMediaResult(createValidImportResult()).firstPictureTime,
      ).toBeUndefined();
      for (const firstPictureTime of [
        null,
        0.016,
        { n: -1, d: 125 },
        { n: 2, d: 0 },
        { n: 2 },
        { n: 2 ** 53, d: 125 },
      ]) {
        const payload = { ...createValidImportResult(), firstPictureTime };
        expect(() => validateImportMediaResult(payload)).toThrow(TypeError);
      }
    });

    it("accepts valid nullable optional fields in probe", () => {
      const validWithNulls = createValidImportResult({
        probe: {
          ...createValidProbe(),
          formatLongName: null,
          videoProfile: null,
          pixelFormat: null,
          bitDepth: null,
          videoStartPts: null,
          videoDurationTicks: null,
          approximateDurationSeconds: null,
          avgFrameRate: null,
          rFrameRate: null,
          reportedFrameCount: null,
          audio: null,
          audioStreams: [],
        },
      });
      expect(validateImportMediaResult(validWithNulls)).toEqual(validWithNulls);
    });

    it("accepts negative start PTS", () => {
      const validWithNegativeStart = createValidImportResult({
        probe: {
          ...createValidProbe(),
          videoStartPts: "-1800" as Pts,
        },
      });
      expect(validateImportMediaResult(validWithNegativeStart)).toEqual(
        validWithNegativeStart,
      );
    });

    it("rejects invalid PTS / TickCount strings in probe", () => {
      expect(() =>
        validateImportMediaResult(
          createValidImportResult({
            probe: {
              ...createValidProbe(),
              videoStartPts: "-0" as Pts,
            },
          }),
        ),
      ).toThrow(TypeError);

      expect(() =>
        validateImportMediaResult(
          createValidImportResult({
            probe: {
              ...createValidProbe(),
              videoDurationTicks: "-1" as TickCount,
            },
          }),
        ),
      ).toThrow(TypeError);

      expect(() =>
        validateImportMediaResult(
          createValidImportResult({
            probe: {
              ...createValidProbe(),
              reportedFrameCount: "invalid" as FrameCount,
            },
          }),
        ),
      ).toThrow(TypeError);
    });

    it.each([-0.5, NaN, Infinity, -Infinity])(
      "normalizes invalid approximateDurationSeconds %s to null",
      (approximateDurationSeconds) => {
        const result = validateImportMediaResult(
          createValidImportResult({
            probe: {
              ...createValidProbe(),
              approximateDurationSeconds,
            },
          }),
        );

        expect(result.probe.approximateDurationSeconds).toBeNull();
      },
    );

    it("rejects invalid videoStreamIndex and videoTimeBase", () => {
      expect(() =>
        validateImportMediaResult(
          createValidImportResult({
            probe: {
              ...createValidProbe(),
              videoStreamIndex: -1,
            },
          }),
        ),
      ).toThrow(TypeError);

      expect(() =>
        validateImportMediaResult(
          createValidImportResult({
            probe: {
              ...createValidProbe(),
              videoTimeBase: { n: 0, d: 1 },
            },
          }),
        ),
      ).toThrow(TypeError);

      expect(() =>
        validateImportMediaResult(
          createValidImportResult({
            probe: {
              ...createValidProbe(),
              videoTimeBase: { n: 1, d: 0 },
            },
          }),
        ),
      ).toThrow(TypeError);
    });

    it("rejects non-objects and null payloads", () => {
      expect(() => validateImportMediaResult(null)).toThrow(TypeError);
      expect(() => validateImportMediaResult(undefined)).toThrow(TypeError);
      expect(() => validateImportMediaResult("string")).toThrow(TypeError);
    });

    it("rejects invalid path, size, or mtime", () => {
      expect(() =>
        validateImportMediaResult(
          createValidImportResult({ path: 123 as unknown as string }),
        ),
      ).toThrow(TypeError);
      expect(() =>
        validateImportMediaResult(createValidImportResult({ size: -1 })),
      ).toThrow(TypeError);
      expect(() =>
        validateImportMediaResult(createValidImportResult({ mtime: NaN })),
      ).toThrow(TypeError);
    });
  });

  describe("validateSourceRevision", () => {
    const revision = {
      path: "/videos/clip.mp4",
      size: 5_242_880,
      mtime: 1_724_976_000,
    };

    it("accepts the three facts and drops anything else", () => {
      expect(
        validateSourceRevision({ ...revision, probe: { videoCodec: "h264" } }),
      ).toStrictEqual(revision);
    });

    it("accepts an empty file and a modification time before the epoch", () => {
      expect(validateSourceRevision({ ...revision, size: 0 }).size).toBe(0);
      expect(validateSourceRevision({ ...revision, mtime: -1 }).mtime).toBe(-1);
    });

    it("rejects a non-object payload", () => {
      expect(() => validateSourceRevision(null)).toThrow(TypeError);
      expect(() => validateSourceRevision("path")).toThrow(TypeError);
    });

    it("rejects a missing or non-string path", () => {
      expect(() => validateSourceRevision({ size: 1, mtime: 1 })).toThrow(TypeError);
      expect(() => validateSourceRevision({ ...revision, path: 123 })).toThrow(
        TypeError,
      );
    });

    it("rejects a size or mtime that is absent, negative, or not a safe integer", () => {
      expect(() => validateSourceRevision({ path: revision.path, mtime: 1 })).toThrow(
        TypeError,
      );
      expect(() => validateSourceRevision({ ...revision, size: -1 })).toThrow(
        TypeError,
      );
      expect(() => validateSourceRevision({ ...revision, size: 1.5 })).toThrow(
        TypeError,
      );
      expect(() => validateSourceRevision({ ...revision, mtime: NaN })).toThrow(
        TypeError,
      );
      expect(() =>
        validateSourceRevision({ ...revision, mtime: Number.MAX_VALUE }),
      ).toThrow(TypeError);
    });
  });
});
