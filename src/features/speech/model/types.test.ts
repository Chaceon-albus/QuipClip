import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  SPEECH_MODEL_INSTALL_ERROR_CODES,
  SPEECH_MODEL_INSTALL_PHASES,
  SPEECH_MODEL_REMOVE_ERROR_CODES,
} from "./types";

/** The text of `file` under `src-tauri/src`. */
function readRust(file: string): string {
  return readFileSync(
    fileURLToPath(new URL(`../../../../src-tauri/src/${file}`, import.meta.url)),
    "utf8",
  );
}

/**
 * Reads the variants of the Rust enum `name` out of `file`, in their order, as the camel-case
 * names that `#[serde(rename_all = "camelCase")]` gives them. The enum body is matched rather
 * than the whole file, so another enum cannot contribute a variant.
 */
function readRustEnum(file: string, name: string): string[] {
  const source = readRust(file);
  const body = new RegExp(`\\npub enum ${name} \\{\\n([\\s\\S]*?)\\n\\}\\n`).exec(
    source,
  );
  expect(body).not.toBeNull();
  // A rename of one variant would change its wire name, and this reading would miss it.
  expect(body![1]).not.toMatch(/#\[serde/);
  const variants = body![1].matchAll(/^ {4}([A-Z][A-Za-z]+),$/gm);
  return Array.from(variants, (match) => match[1][0].toLowerCase() + match[1].slice(1));
}

describe("speech model wire types (ADR 085)", () => {
  it("names the errors of the install as the Rust ModelInstallErrorCode does, in its order", () => {
    expect(readRustEnum("speech/model/install.rs", "ModelInstallErrorCode")).toEqual([
      ...SPEECH_MODEL_INSTALL_ERROR_CODES,
    ]);
  });

  it("names the errors of the removal as the Rust ModelRemoveErrorCode does, in its order", () => {
    expect(readRustEnum("speech/model/remove.rs", "ModelRemoveErrorCode")).toEqual([
      ...SPEECH_MODEL_REMOVE_ERROR_CODES,
    ]);
  });

  it("names the steps of the install as the Rust PhaseName does, in its order", () => {
    expect(readRustEnum("commands/speech_model.rs", "PhaseName")).toEqual([
      ...SPEECH_MODEL_INSTALL_PHASES,
    ]);
  });

  it("knows each end of the install that the Rust Outcome names", () => {
    expect(readRustEnum("commands/speech_model.rs", "Outcome").sort()).toEqual(
      ["canceled", "failed", "installed"].sort(),
    );
  });

  it("reads the offer of the command with the field names of the page", () => {
    const source = readRust("commands/speech_model.rs");
    const body = /\npub struct SpeechModelOffer \{\n([\s\S]*?)\n\}\n/.exec(source);
    expect(body).not.toBeNull();
    const fields = Array.from(body![1].matchAll(/^ {4}pub ([a-z_]+):/gm), (match) =>
      match[1].replace(/_([a-z])/g, (_, letter: string) => letter.toUpperCase()),
    );
    expect(fields).toEqual([
      "name",
      "authors",
      "license",
      "downloadSize",
      "hosts",
      "directory",
    ]);
  });
});
