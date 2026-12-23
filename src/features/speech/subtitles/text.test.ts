import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import cases from "./subtitleTextCases.json";
import {
  cleanSubtitleText,
  isSubtitleTextTooLong,
  MAX_CUE_TEXT_CHARACTERS,
} from "./text";

interface TextCase {
  readonly name: string;
  readonly text?: string;
  readonly utf16?: readonly number[];
  readonly clean: string;
}

const CASES: readonly TextCase[] = cases.cases;

const textOf = ({ text, utf16 = [] }: TextCase): string =>
  text ?? String.fromCharCode(...utf16);

describe("cleanSubtitleText (ADR 094, ADR 095)", () => {
  it("reads the shared samples", () => {
    expect(CASES.length).toBeGreaterThanOrEqual(30);
  });

  it.each(CASES.map((entry) => [entry.name, entry] as const))(
    "cleans the shared sample %s as Rust does",
    (_name, entry) => {
      expect(cleanSubtitleText(textOf(entry))).toBe(entry.clean);
    },
  );

  it("changes nothing in a clean text", () => {
    for (const { clean, name } of CASES) {
      expect(cleanSubtitleText(clean), name).toBe(clean);
    }
  });

  it("takes a time in proportion to the length of the text", () => {
    const spaces = " ".repeat(1 << 20);
    const started = performance.now();
    expect(cleanSubtitleText(`a${spaces}b${spaces}`)).toHaveLength((1 << 20) + 2);
    // A quadratic step would pass this limit by far.
    expect(performance.now() - started).toBeLessThan(5_000);
  });
});

describe("isSubtitleTextTooLong", () => {
  it("counts Unicode scalar values, as Rust does", () => {
    for (const character of ["a", "字", "😀"]) {
      const longest = character.repeat(MAX_CUE_TEXT_CHARACTERS);
      expect(isSubtitleTextTooLong(longest), character).toBe(false);
      expect(isSubtitleTextTooLong(longest + character), character).toBe(true);
    }
    // A line feed counts too.
    expect(isSubtitleTextTooLong(`\n${"a".repeat(MAX_CUE_TEXT_CHARACTERS)}`)).toBe(
      true,
    );
    expect(isSubtitleTextTooLong("")).toBe(false);
  });

  it("has the limit of save_subtitles", () => {
    const rust = readFileSync("src-tauri/src/speech/subtitle_file/mod.rs", "utf8");
    expect(rust).toContain("pub const MAX_TEXT_CHARS: usize = 1_000;");
    expect(MAX_CUE_TEXT_CHARACTERS).toBe(1_000);
  });
});
