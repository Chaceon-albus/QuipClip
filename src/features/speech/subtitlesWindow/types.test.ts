import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { SHORTCUT_ACTIONS } from "@/components/layout/shortcutBindings";
import { encodeCurrentSubtitle, encodeSubtitleList } from "./protocol";
import {
  BACKEND_SUBTITLES_WINDOW_ERROR_CODES,
  MAX_SUBTITLE_ROWS,
  MAX_SUBTITLE_TEXT_CHARACTERS,
  SUBTITLES_RECOGNITION_STEPS,
  SUBTITLES_SHORTCUT_ACTIONS,
  SUBTITLES_WINDOW_FAILURE_CODES,
} from "./types";

function readRust(file: string): string {
  return readFileSync(
    fileURLToPath(new URL(`../../../../src-tauri/src/${file}`, import.meta.url)),
    "utf8",
  );
}

/**
 * Reads the variants of the Rust enum `name` of the commands of the subtitle window, in their
 * order, as the camel-case names that `#[serde(rename_all = "camelCase")]` gives them. The enum
 * body is matched rather than the whole file, so another enum cannot contribute a variant.
 */
function readRustEnum(name: string): string[] {
  const body = new RegExp(`\\npub enum ${name} \\{\\n([\\s\\S]*?)\\n\\}\\n`).exec(
    readRust("commands/subtitles_window.rs"),
  );
  expect(body).not.toBeNull();
  const variants = body![1].matchAll(/^ {4}([A-Z][A-Za-z]+),$/gm);
  return Array.from(variants, (match) => match[1][0].toLowerCase() + match[1].slice(1));
}

/** Reads the names of the fields of the Rust struct `name` of `file`, in the camel case of the JSON. */
function readRustFields(
  name: string,
  file = "commands/subtitles_window/list.rs",
): string[] {
  const body = new RegExp(`\\npub struct ${name} \\{\\n([\\s\\S]*?)\\n\\}\\n`).exec(
    readRust(file),
  );
  expect(body).not.toBeNull();
  return Array.from(body![1].matchAll(/^ {4}pub ([a-z_]+):/gm), (match) =>
    match[1].replace(/_([a-z])/g, (_match, letter: string) => letter.toUpperCase()),
  );
}

/** Reads the limit `name` of a list, such as `100_000`. */
function readRustLimit(name: string): number {
  const match = new RegExp(`pub const ${name}: usize = ([0-9_]+);`).exec(
    readRust("commands/subtitles_window/list.rs"),
  );
  expect(match).not.toBeNull();
  return Number(match![1].replaceAll("_", ""));
}

describe("the types of the subtitle window (ADR 091)", () => {
  it("names the codes of the commands as the Rust enum does, in its order", () => {
    expect(readRustEnum("SubtitlesWindowErrorCode")).toEqual([
      ...BACKEND_SUBTITLES_WINDOW_ERROR_CODES,
    ]);
    expect(new Set(SUBTITLES_WINDOW_FAILURE_CODES).size).toBe(
      BACKEND_SUBTITLES_WINDOW_ERROR_CODES.length + 2,
    );
  });

  it("names the actions as the Rust enum does, in its order", () => {
    expect(readRustEnum("SubtitlesShortcutAction")).toEqual([
      ...SUBTITLES_SHORTCUT_ACTIONS,
    ]);
  });

  it("names the steps of a recognition as the Rust enum does, in its order", () => {
    expect(readRustEnum("SubtitlesRecognitionStep")).toEqual([
      ...SUBTITLES_RECOGNITION_STEPS,
    ]);
  });

  it("names only actions of the key table of the main window", () => {
    // The main window runs the action by its name, so an unknown name would do nothing.
    const known: readonly string[] = SHORTCUT_ACTIONS;
    expect(SUBTITLES_SHORTCUT_ACTIONS.filter((name) => !known.includes(name))).toEqual(
      [],
    );
  });

  it("writes the fields of a list that the Rust types have", () => {
    // Rust refuses a key that it does not know, and a list without a key that is not optional.
    const wire = encodeSubtitleList({
      revision: 1,
      truncated: false,
      groups: [{ clipId: "a", subtitles: 1, videoName: null, rows: [] }],
      videos: [
        { sourceId: "a", name: "a.mp4", hasSubtitles: false, canRecognize: true },
      ],
    });
    expect(Object.keys(wire)).toEqual(readRustFields("SubtitleList"));
    expect(Object.keys(wire.groups[0])).toEqual(readRustFields("SubtitleGroup"));
    expect(Object.keys(wire.videos[0])).toEqual(readRustFields("SubtitleVideo"));
  });

  it("writes the fields of the current row that the Rust types have", () => {
    const wire = encodeCurrentSubtitle({
      revision: 1,
      row: null,
      recognition: { name: "a.mp4", step: "starting", percent: null },
      sequence: 1,
    });
    const file = "commands/subtitles_window.rs";
    expect(Object.keys(wire)).toEqual(readRustFields("CurrentSubtitle", file));
    expect(Object.keys(wire.recognition ?? {})).toEqual(
      readRustFields("SubtitlesRecognition", file),
    );
  });

  it("has the limits that Rust checks", () => {
    expect(readRustLimit("MAX_ROWS")).toBe(MAX_SUBTITLE_ROWS);
    expect(readRustLimit("MAX_TEXT_CHARS")).toBe(MAX_SUBTITLE_TEXT_CHARACTERS);
  });
});
