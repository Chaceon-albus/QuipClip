import { describe, expect, it } from "vitest";
import {
  parseSpeechModelInstallEnd,
  parseSpeechModelInstallErrorObject,
  parseSpeechModelInstallMessage,
  parseSpeechModelInstallProgress,
  parseSpeechModelInstallStarted,
  parseSpeechModelOffer,
  parseSpeechModelRemoveErrorObject,
  toSpeechModelInstallError,
  toSpeechModelRemoveError,
} from "./protocol";
import {
  SPEECH_MODEL_INSTALL_ERROR_CODES,
  SPEECH_MODEL_REMOVE_ERROR_CODES,
  SpeechModelInstallError,
  SpeechModelRemoveError,
} from "./types";

const OFFER = {
  name: "Fun-ASR-Nano-2512 Q8_0",
  authors: "Tongyi Lab, Alibaba Group",
  license: {
    name: "FunASR Model Open Source License Agreement 1.1",
    url: "https://github.com/modelscope/FunASR/blob/main/MODEL_LICENSE",
  },
  downloadSize: 892_512_128,
  hosts: ["hf-mirror.com", "huggingface.co"],
  directory:
    "/Users/u/Library/Application Support/io.github.capric98.quipclip/models/fun-asr-nano-2512-q8_0",
};

describe("parseSpeechModelOffer", () => {
  it("reads the offer of Rust", () => {
    expect(parseSpeechModelOffer(OFFER)).toEqual(OFFER);
  });

  it("refuses an offer of the wrong shape", () => {
    const cases: unknown[] = [
      null,
      "offer",
      [],
      { ...OFFER, name: "" },
      { ...OFFER, name: " " },
      { ...OFFER, authors: 1 },
      { ...OFFER, license: null },
      { ...OFFER, license: { name: "", url: OFFER.license.url } },
      { ...OFFER, license: { name: OFFER.license.name } },
      { ...OFFER, license: { name: OFFER.license.name, url: "http://example.test/L" } },
      { ...OFFER, license: { name: OFFER.license.name, url: "https://" } },
      { ...OFFER, license: { name: OFFER.license.name, url: "https:" } },
      { ...OFFER, license: { name: OFFER.license.name, url: "ftp://example.test/L" } },
      { ...OFFER, license: { name: OFFER.license.name, url: "example.test/L" } },
      { ...OFFER, license: { name: OFFER.license.name, url: "" } },
      { ...OFFER, downloadSize: 0 },
      { ...OFFER, downloadSize: -1 },
      { ...OFFER, downloadSize: 1.5 },
      { ...OFFER, downloadSize: "892512128" },
      { ...OFFER, hosts: [] },
      { ...OFFER, hosts: "hf-mirror.com" },
      { ...OFFER, hosts: ["hf-mirror.com", ""] },
      { ...OFFER, hosts: ["hf-mirror.com", 1] },
      { ...OFFER, hosts: ["hf-mirror.com", "hf-mirror.com"] },
      { ...OFFER, directory: "" },
      { ...OFFER, directory: undefined },
    ];
    for (const reply of cases) {
      expect(parseSpeechModelOffer(reply), JSON.stringify(reply)).toBeNull();
    }
  });

  it("takes an HTTPS URL of the licence with a host", () => {
    for (const url of ["https://example.test", "https://example.test/a/b?c=d"]) {
      expect(
        parseSpeechModelOffer({ ...OFFER, license: { name: OFFER.license.name, url } }),
        url,
      ).toMatchObject({ license: { url } });
    }
  });

  it("keeps only the fields of the offer", () => {
    expect(
      parseSpeechModelOffer({
        ...OFFER,
        extra: 1,
        license: { ...OFFER.license, extra: 2 },
      }),
    ).toEqual(OFFER);
  });
});

describe("parseSpeechModelInstallStarted", () => {
  it("reads the job id and refuses another reply", () => {
    expect(parseSpeechModelInstallStarted({ jobId: 3 })).toEqual({ jobId: 3 });
    for (const reply of [
      null,
      {},
      { jobId: 0 },
      { jobId: -1 },
      { jobId: 1.5 },
      { jobId: "3" },
    ]) {
      expect(parseSpeechModelInstallStarted(reply), JSON.stringify(reply)).toBeNull();
    }
  });
});

describe("parseSpeechModelInstallProgress", () => {
  it("reads the download with its two counts and the install step with none", () => {
    expect(
      parseSpeechModelInstallProgress({
        type: "progress",
        phase: "download",
        received: 5,
        total: 9,
      }),
    ).toEqual({ phase: "download", received: 5, total: 9 });
    expect(
      parseSpeechModelInstallProgress({
        type: "progress",
        phase: "download",
        received: 9,
        total: 9,
      }),
    ).toEqual({ phase: "download", received: 9, total: 9 });
    expect(
      parseSpeechModelInstallProgress({ type: "progress", phase: "install" }),
    ).toEqual({
      phase: "install",
      received: null,
      total: null,
    });
  });

  it("refuses a progress message of the wrong shape", () => {
    const cases: unknown[] = [
      { type: "progress", phase: "download" },
      { type: "progress", phase: "download", received: 5 },
      { type: "progress", phase: "download", received: 10, total: 9 },
      { type: "progress", phase: "download", received: -1, total: 9 },
      { type: "progress", phase: "install", received: 1, total: 1 },
      { type: "progress", phase: "extract" },
      { type: "end", phase: "install" },
      { phase: "install" },
    ];
    for (const message of cases) {
      expect(
        parseSpeechModelInstallProgress(message),
        JSON.stringify(message),
      ).toBeNull();
    }
  });
});

describe("parseSpeechModelInstallEnd", () => {
  it("reads each end of Rust", () => {
    expect(parseSpeechModelInstallEnd({ type: "end", outcome: "installed" })).toEqual({
      outcome: "installed",
    });
    expect(parseSpeechModelInstallEnd({ type: "end", outcome: "canceled" })).toEqual({
      outcome: "canceled",
    });
    expect(
      parseSpeechModelInstallEnd({
        type: "end",
        outcome: "failed",
        error: { code: "hashMismatch", detail: "x" },
      }),
    ).toEqual({ outcome: "failed", code: "hashMismatch", detail: "x" });
    expect(
      parseSpeechModelInstallEnd({
        type: "end",
        outcome: "failed",
        error: { code: "busy" },
      }),
    ).toEqual({ outcome: "failed", code: "busy", detail: null });
  });

  it("refuses an end of the wrong shape", () => {
    const cases: unknown[] = [
      { type: "end", outcome: "installed", error: { code: "busy" } },
      { type: "end", outcome: "failed" },
      { type: "end", outcome: "failed", error: { code: "invalidResponse" } },
      { type: "end", outcome: "failed", error: { code: "archiveInvalid" } },
      { type: "end", outcome: "failed", error: { code: "busy", detail: 1 } },
      { type: "end", outcome: "done" },
      { type: "progress", outcome: "installed" },
    ];
    for (const message of cases) {
      expect(parseSpeechModelInstallEnd(message), JSON.stringify(message)).toBeNull();
    }
  });
});

describe("parseSpeechModelInstallMessage", () => {
  it("sorts each message by its kind", () => {
    expect(
      parseSpeechModelInstallMessage({ type: "progress", phase: "install" }).kind,
    ).toBe("progress");
    expect(
      parseSpeechModelInstallMessage({ type: "end", outcome: "canceled" }).kind,
    ).toBe("end");
    expect(parseSpeechModelInstallMessage({ type: "other" }).kind).toBe("invalid");
    expect(parseSpeechModelInstallMessage(null).kind).toBe("invalid");
  });
});

describe("the error objects", () => {
  it("know each code of the install and of the removal, and no other", () => {
    for (const code of SPEECH_MODEL_INSTALL_ERROR_CODES) {
      expect(parseSpeechModelInstallErrorObject({ code })).toEqual({
        code,
        detail: null,
      });
    }
    for (const code of SPEECH_MODEL_REMOVE_ERROR_CODES) {
      expect(parseSpeechModelRemoveErrorObject({ code, detail: "d" })).toEqual({
        code,
        detail: "d",
      });
    }
    // Each list has a code that the other does not have.
    expect(parseSpeechModelInstallErrorObject({ code: "removeFailed" })).toBeNull();
    expect(parseSpeechModelRemoveErrorObject({ code: "hashMismatch" })).toBeNull();
    expect(parseSpeechModelInstallErrorObject({ code: "invalidResponse" })).toBeNull();
    expect(parseSpeechModelRemoveErrorObject({ code: "invalidResponse" })).toBeNull();
    expect(parseSpeechModelInstallErrorObject("busy")).toBeNull();
  });

  it("maps a rejection to its error, and an unknown one to commandExecutionFailed", () => {
    const install = toSpeechModelInstallError({ code: "busy" });
    expect(install).toBeInstanceOf(SpeechModelInstallError);
    expect([install.code, install.detail]).toEqual(["busy", null]);
    const unknownInstall = toSpeechModelInstallError(new Error("boom"));
    expect([unknownInstall.code, unknownInstall.detail]).toEqual([
      "commandExecutionFailed",
      "boom",
    ]);
    const same = new SpeechModelInstallError("invalidResponse");
    expect(toSpeechModelInstallError(same)).toBe(same);

    const removal = toSpeechModelRemoveError({
      code: "removeFailed",
      detail: "denied",
    });
    expect(removal).toBeInstanceOf(SpeechModelRemoveError);
    expect([removal.code, removal.detail]).toEqual(["removeFailed", "denied"]);
    const unknownRemoval = toSpeechModelRemoveError("text");
    expect([unknownRemoval.code, unknownRemoval.detail]).toEqual([
      "commandExecutionFailed",
      "text",
    ]);
    const sameRemoval = new SpeechModelRemoveError("busy");
    expect(toSpeechModelRemoveError(sameRemoval)).toBe(sameRemoval);
  });
});
