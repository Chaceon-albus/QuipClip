import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  BACKEND_SUBTITLE_SAVE_ERROR_CODES,
  SUBTITLE_SAVE_FAILURE_CODES,
} from "./types";

/**
 * Reads the variants of the Rust enum `name` out of `file` under `src-tauri/src`, in their order,
 * as the camel-case names that `#[serde(rename_all = "camelCase")]` gives them. The enum body is
 * matched rather than the whole file, so another enum cannot contribute a variant.
 */
function readRustEnum(file: string, name: string): string[] {
  const source = readFileSync(
    fileURLToPath(new URL(`../../../../src-tauri/src/${file}`, import.meta.url)),
    "utf8",
  );
  const body = new RegExp(`\\npub enum ${name} \\{\\n([\\s\\S]*?)\\n\\}\\n`).exec(
    source,
  );
  expect(body).not.toBeNull();
  const variants = body![1].matchAll(/^ {4}([A-Z][A-Za-z]+),$/gm);
  return Array.from(variants, (match) => match[1][0].toLowerCase() + match[1].slice(1));
}

describe("the wire types of Save Subtitles (ADR 085)", () => {
  it("names the codes of the command as the Rust enum does, in its order", () => {
    expect(readRustEnum("commands/subtitles.rs", "SubtitlesErrorCode")).toEqual([
      ...BACKEND_SUBTITLE_SAVE_ERROR_CODES,
    ]);
  });

  it("gives a failure each code of Rust but canceled, and the two codes of the page", () => {
    expect([...SUBTITLE_SAVE_FAILURE_CODES]).toEqual([
      ...BACKEND_SUBTITLE_SAVE_ERROR_CODES.filter((code) => code !== "canceled"),
      "invalidResponse",
      "unknown",
    ]);
  });
});
