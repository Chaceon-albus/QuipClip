import { describe, expect, it } from "vitest";
import { RecoveryCommandError } from "./types";
import {
  normalizeRecoveryCommandError,
  validateRecoveryStartResult,
} from "./validation";

describe("recovery answer validation", () => {
  it("validates the token of start_recovery", () => {
    expect(validateRecoveryStartResult({ token: "12" })).toEqual({ token: "12" });
    for (const value of [
      { token: 12 },
      { token: "" },
      { token: "a1" },
      {},
      null,
      "12",
    ]) {
      expect(() => validateRecoveryStartResult(value)).toThrow(TypeError);
    }
    expect(() => validateRecoveryStartResult({ token: "1", extra: 1 })).toThrow(
      TypeError,
    );
  });

  it("normalizes a rejection with no English sentence of the page", () => {
    expect(normalizeRecoveryCommandError("invalid args `token`")).toMatchObject({
      code: "unknown",
      detail: "invalid args `token`",
    });
    expect(
      normalizeRecoveryCommandError({ code: "readFailed", detail: "x" }),
    ).toMatchObject({
      code: "readFailed",
      detail: "x",
    });
    expect(normalizeRecoveryCommandError({ code: "nope" }).code).toBe("unknown");
    const local = normalizeRecoveryCommandError(new TypeError("Invalid shape"));
    expect(local.code).toBe("unknown");
    expect(local.detail).toBeUndefined();
    const known = new RecoveryCommandError({ code: "offerNotFound" });
    expect(normalizeRecoveryCommandError(known)).toBe(known);
  });
});
