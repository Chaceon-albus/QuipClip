import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  APPLE_SPEECH_REASONS,
  BACKEND_SPEECH_STATUS_ERROR_CODES,
  MAX_APPLE_SPEECH_DETAIL,
  SPEECH_MODEL_STATES,
  SpeechStatusError,
} from "./types";
import { normalizeSpeechStatusError, validateSpeechEngineStatus } from "./validation";

/**
 * Reads the variants of `pub enum <name>` of a file under `src-tauri/src`, in camelCase, as
 * serde writes them with `rename_all = "camelCase"`.
 */
function readRustEnum(file: string, name: string): string[] {
  const source = readFileSync(
    fileURLToPath(new URL(`../../../src-tauri/src/${file}`, import.meta.url)),
    "utf8",
  );
  const match = new RegExp(`pub enum ${name} \\{([\\s\\S]*?)\\n\\}`).exec(source);
  expect(match, name).not.toBeNull();
  return Array.from(
    match![1].matchAll(/^\s*([A-Z][A-Za-z0-9]*),$/gm),
    (variant) => variant[1].charAt(0).toLowerCase() + variant[1].slice(1),
  );
}

const LOCALES = [
  { language: "zh", locale: "zh-CN", supported: true, installed: true },
  { language: "en", locale: "en-US", supported: true, installed: false },
  { language: "ja", locale: "ja-JP", supported: false, installed: false },
];

/** An answer of `speech_engine_status`, as the Rust test of its shape pins it. */
function answer(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    appleSpeech: { available: true, locales: LOCALES },
    funAsrNano: { model: "available" },
    ...overrides,
  };
}

describe("the codes of the wire", () => {
  it("are the codes that Rust writes", () => {
    // A code that only Rust knows would make each answer with it invalid in the page.
    expect(readRustEnum("speech/status.rs", "AppleSpeechReason")).toEqual([
      ...APPLE_SPEECH_REASONS,
    ]);
    expect(readRustEnum("speech/model/completion.rs", "ModelState")).toEqual([
      ...SPEECH_MODEL_STATES,
    ]);
    expect(readRustEnum("commands/speech_status.rs", "SpeechStatusErrorCode")).toEqual([
      ...BACKEND_SPEECH_STATUS_ERROR_CODES,
    ]);
  });
});

describe("validateSpeechEngineStatus", () => {
  it("reads an answer with an available engine", () => {
    expect(validateSpeechEngineStatus(answer())).toEqual(answer());
  });

  it("reads each reason of an engine that is not available", () => {
    for (const reason of [
      "unsupportedTarget",
      "macosVersionUnknown",
      "macosTooOld",
      "probeFailed",
    ]) {
      const value = answer({
        appleSpeech: { available: false, reason, locales: [] },
        funAsrNano: { model: "missing" },
      });
      expect(validateSpeechEngineStatus(value), reason).toEqual(value);
    }
    const unavailable = answer({
      appleSpeech: { available: false, reason: "speechUnavailable", locales: LOCALES },
    });
    expect(validateSpeechEngineStatus(unavailable)).toEqual(unavailable);
    const noLocale = answer({
      appleSpeech: {
        available: false,
        reason: "noSupportedLocale",
        locales: LOCALES.map((locale) => ({
          ...locale,
          supported: false,
          installed: false,
        })),
      },
      funAsrNano: { model: "incomplete" },
    });
    expect(validateSpeechEngineStatus(noLocale)).toEqual(noLocale);
  });

  it("reads the cause of a failed probe, up to its bound in UTF-8 bytes", () => {
    const failed = (detail: unknown) =>
      answer({
        appleSpeech: { available: false, reason: "probeFailed", detail, locales: [] },
      });
    for (const detail of [
      "the worker did not start: Permission denied (os error 13)",
      "a".repeat(MAX_APPLE_SPEECH_DETAIL),
      // 3 bytes each in UTF-8: 341 of them and a final `…` make 1026 bytes, one less is 1023.
      `${"語".repeat(340)}…`,
    ]) {
      expect(validateSpeechEngineStatus(failed(detail))).toEqual(failed(detail));
    }
    for (const detail of [
      "",
      "a".repeat(MAX_APPLE_SPEECH_DETAIL + 1),
      `${"語".repeat(341)}…`,
      42,
      null,
    ]) {
      expect(validateSpeechEngineStatus(failed(detail)), String(detail)).toBeNull();
    }
    // Only probeFailed has a cause.
    for (const reason of ["unsupportedTarget", "macosVersionUnknown", "macosTooOld"]) {
      expect(
        validateSpeechEngineStatus(
          answer({
            appleSpeech: { available: false, reason, detail: "x", locales: [] },
          }),
        ),
      ).toBeNull();
    }
    expect(
      validateSpeechEngineStatus(
        answer({
          appleSpeech: {
            available: false,
            reason: "speechUnavailable",
            detail: "x",
            locales: LOCALES,
          },
        }),
      ),
    ).toBeNull();
    expect(
      validateSpeechEngineStatus(
        answer({ appleSpeech: { available: true, detail: "x", locales: LOCALES } }),
      ),
    ).toBeNull();
  });

  it("has the bound of Rust", () => {
    const source = readFileSync(
      fileURLToPath(
        new URL("../../../src-tauri/src/speech/status.rs", import.meta.url),
      ),
      "utf8",
    );
    expect(/pub const MAX_DETAIL: usize = (\d+);/.exec(source)?.[1]).toBe(
      String(MAX_APPLE_SPEECH_DETAIL),
    );
  });

  it("refuses an answer that Rust does not write", () => {
    const invalid: unknown[] = [
      null,
      "status",
      [],
      answer({ extra: 1 }),
      { appleSpeech: answer().appleSpeech },
      // An available engine with no locale, with a reason, or with no supported locale.
      answer({ appleSpeech: { available: true, locales: [] } }),
      answer({
        appleSpeech: { available: true, reason: "probeFailed", locales: LOCALES },
      }),
      answer({
        appleSpeech: {
          available: true,
          locales: LOCALES.map((locale) => ({
            ...locale,
            supported: false,
            installed: false,
          })),
        },
      }),
      // An engine that is not available with no reason or an unknown reason.
      answer({ appleSpeech: { available: false, locales: [] } }),
      answer({ appleSpeech: { available: false, reason: "tooOld", locales: [] } }),
      // Locales where the probe gave none, and none where the probe gave them.
      answer({
        appleSpeech: { available: false, reason: "probeFailed", locales: LOCALES },
      }),
      answer({
        appleSpeech: {
          available: false,
          reason: "unsupportedTarget",
          locales: LOCALES,
        },
      }),
      answer({
        appleSpeech: { available: false, reason: "speechUnavailable", locales: [] },
      }),
      // A supported locale with noSupportedLocale.
      answer({
        appleSpeech: {
          available: false,
          reason: "noSupportedLocale",
          locales: LOCALES,
        },
      }),
      // The locales in another order, with a wrong locale, short, or with an extra key.
      answer({
        appleSpeech: { available: true, locales: [LOCALES[1], LOCALES[0], LOCALES[2]] },
      }),
      answer({
        appleSpeech: {
          available: true,
          locales: [{ ...LOCALES[0], locale: "zh-TW" }, LOCALES[1], LOCALES[2]],
        },
      }),
      answer({ appleSpeech: { available: true, locales: LOCALES.slice(0, 2) } }),
      answer({
        appleSpeech: {
          available: true,
          locales: [{ ...LOCALES[0], extra: true }, LOCALES[1], LOCALES[2]],
        },
      }),
      // A locale that is installed and not supported.
      answer({
        appleSpeech: {
          available: true,
          locales: [LOCALES[0], LOCALES[1], { ...LOCALES[2], installed: true }],
        },
      }),
      // A flag that is not a boolean.
      answer({ appleSpeech: { available: "true", locales: LOCALES } }),
      answer({
        appleSpeech: {
          available: true,
          locales: [{ ...LOCALES[0], supported: 1 }, LOCALES[1], LOCALES[2]],
        },
      }),
      // A model state that Rust does not write, or an extra key.
      answer({ funAsrNano: { model: "installed" } }),
      answer({ funAsrNano: { model: "available", available: true } }),
      answer({ funAsrNano: null }),
    ];
    for (const value of invalid) {
      expect(validateSpeechEngineStatus(value), JSON.stringify(value)).toBeNull();
    }
  });
});

describe("normalizeSpeechStatusError", () => {
  it("keeps a known code and its detail", () => {
    const error = normalizeSpeechStatusError({ code: "unsupportedTarget" });
    expect(error).toBeInstanceOf(SpeechStatusError);
    expect(error.code).toBe("unsupportedTarget");
    expect(error.detail).toBeUndefined();
    const failed = normalizeSpeechStatusError({
      code: "commandExecutionFailed",
      detail: "task panicked",
    });
    expect(failed.code).toBe("commandExecutionFailed");
    expect(failed.detail).toBe("task panicked");
  });

  it("gives unknown for anything else", () => {
    expect(normalizeSpeechStatusError({ code: "busy" }).code).toBe("unknown");
    const refused = normalizeSpeechStatusError(
      "Command speech_engine_status not allowed",
    );
    expect(refused.code).toBe("unknown");
    expect(refused.detail).toBe("Command speech_engine_status not allowed");
    expect(normalizeSpeechStatusError(new Error("no runtime")).detail).toBe(
      "no runtime",
    );
    expect(normalizeSpeechStatusError(undefined).code).toBe("unknown");
    const same = new SpeechStatusError("unsupportedTarget");
    expect(normalizeSpeechStatusError(same)).toBe(same);
  });
});
