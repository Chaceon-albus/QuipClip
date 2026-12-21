import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  MAX_SUGGESTED_NAME_CHARS,
  subtitleFileNameFor,
  suggestedSubtitleFileName,
  type SubtitleNameFacts,
} from "./fileName";

const NONE: SubtitleNameFacts = {
  projectFileName: null,
  proposedPath: null,
  firstSourceFileName: null,
};

describe("suggestedSubtitleFileName (ADR 085)", () => {
  it("takes the name of the project file first", () => {
    expect(
      suggestedSubtitleFileName({
        projectFileName: "interview.qcproj",
        proposedPath: "/work/other.qcproj",
        firstSourceFileName: "clip.mp4",
      }),
    ).toBe("interview.srt");
  });

  it("takes the name of the proposed path of a restore when the project has no file", () => {
    expect(
      suggestedSubtitleFileName({
        ...NONE,
        proposedPath: "/work/restored.qcproj",
        firstSourceFileName: "clip.mp4",
      }),
    ).toBe("restored.srt");
    expect(
      suggestedSubtitleFileName({
        ...NONE,
        proposedPath: "C:\\Work\\restored.qcproj",
      }),
    ).toBe("restored.srt");
  });

  it("takes the name of the first source when the project has no name", () => {
    expect(
      suggestedSubtitleFileName({ ...NONE, firstSourceFileName: "clip.mp4" }),
    ).toBe("clip.srt");
  });

  it("suggests no name with no project name and no source", () => {
    expect(suggestedSubtitleFileName(NONE)).toBeNull();
  });
});

describe("subtitleFileNameFor", () => {
  it("puts .srt in place of the last extension, as Save As does for a source", () => {
    expect(subtitleFileNameFor("clip.mp4")).toBe("clip.srt");
    expect(subtitleFileNameFor("a.tar.gz")).toBe("a.tar.srt");
    expect(subtitleFileNameFor("clip")).toBe("clip.srt");
    expect(subtitleFileNameFor("clip.srt")).toBe("clip.srt");
    // A leading dot does not start an extension, and neither does a trailing dot.
    expect(subtitleFileNameFor(".hidden")).toBe(".hidden.srt");
    expect(subtitleFileNameFor("clip.")).toBe("clip..srt");
  });

  it("removes each character that save_subtitles refuses", () => {
    expect(subtitleFileNameFor("line\nbreak.mp4")).toBe("linebreak.srt");
    expect(subtitleFileNameFor("tab\tand\u007fdel\u0085.mov")).toBe("tabanddel.srt");
    expect(subtitleFileNameFor("a/b.mp4")).toBe("ab.srt");
    // Other characters stay, also a backslash and a colon.
    expect(subtitleFileNameFor("会议 1: a\\b.mp4")).toBe("会议 1: a\\b.srt");
  });

  it("suggests no name when no character is left before .srt", () => {
    expect(subtitleFileNameFor("\n.mp4")).toBeNull();
    expect(subtitleFileNameFor("")).toBeNull();
  });

  it("suggests no name that is longer than save_subtitles takes", () => {
    // Each character is one code point and two UTF-16 units.
    const longest = "😀".repeat(MAX_SUGGESTED_NAME_CHARS - 4);
    expect(subtitleFileNameFor(`${longest}.mp4`)).toBe(`${longest}.srt`);
    expect(subtitleFileNameFor(`${longest}x.mp4`)).toBeNull();
  });

  it("uses the bound of the Rust command", () => {
    const rust = readFileSync(
      fileURLToPath(
        new URL("../../../../src-tauri/src/commands/subtitles.rs", import.meta.url),
      ),
      "utf8",
    );
    expect(rust).toContain("pub const MAX_SUGGESTED_NAME_CHARS: usize = 1_000;");
    expect(MAX_SUGGESTED_NAME_CHARS).toBe(1000);
  });
});
