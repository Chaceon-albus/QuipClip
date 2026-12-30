import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  RECOGNITION_PREPARATION_ERROR_CODES,
  RECOGNITION_PREPARING_STEPS,
  RECOGNITION_RUN_ERROR_CODES,
  RECOGNITION_START_ERROR_CODES,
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
  const variants = body![1].matchAll(/^ {4}([A-Z][A-Za-z]+),$/gm);
  return Array.from(variants, (match) => match[1][0].toLowerCase() + match[1].slice(1));
}

describe("recognition wire types (ADR 085)", () => {
  it("names the failures of the run as the Rust RunCode does, in its order", () => {
    expect(readRustEnum("speech/recognition/job.rs", "RunCode")).toEqual([
      ...RECOGNITION_RUN_ERROR_CODES,
    ]);
  });

  it("names the steps of the preparation as the Rust PreparingStep does, in its order", () => {
    expect(readRustEnum("speech/recognition/job.rs", "PreparingStep")).toEqual([
      ...RECOGNITION_PREPARING_STEPS,
    ]);
  });

  it("names the codes of the preparation as the Rust list does, in its order", () => {
    const body =
      /\npub const PREPARATION_END_CODES: \[ExportErrorCode; (\d+)\] = \[\n([\s\S]*?)\n\];\n/.exec(
        readRust("speech/recognition/job.rs"),
      );
    expect(body).not.toBeNull();
    const codes = Array.from(
      body![2].matchAll(/^ {4}ExportErrorCode::([A-Z][A-Za-z]+),$/gm),
      (match) => match[1][0].toLowerCase() + match[1].slice(1),
    );
    expect(codes).toHaveLength(Number(body![1]));
    expect(codes).toEqual([...RECOGNITION_PREPARATION_ERROR_CODES]);
  });

  it("names the refusals of the commands as the Rust command does, in its order", () => {
    expect(
      readRustEnum("commands/speech_recognition.rs", "RecognitionErrorCode"),
    ).toEqual([...RECOGNITION_START_ERROR_CODES]);
  });
});
