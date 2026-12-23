/** The two buttons of the bar of the subtitle window (ADR 094, "The bar of the subtitle window"). */

import { describe, expect, it } from "vitest";
import type { SubtitleVideo } from "@/features/speech/subtitlesWindow";
import { nameParts, presentSubtitlesBar } from "./subtitlesBarModel";

const video = (sourceId: string, hasSubtitles: boolean): SubtitleVideo => ({
  sourceId,
  name: `${sourceId}.mp4`,
  hasSubtitles,
});

const A = video("a", true);
const B = video("b", false);
const C = video("c", true);

describe("presentSubtitlesBar", () => {
  it("offers nothing with no video", () => {
    expect(presentSubtitlesBar([], false)).toEqual({
      canImport: false,
      importFrom: null,
      canExport: false,
      originalVideos: [],
    });
  });

  it("imports for the one video with a click, and shows no name in the export menu", () => {
    expect(presentSubtitlesBar([A], false)).toEqual({
      canImport: true,
      importFrom: { kind: "video", video: A },
      canExport: true,
      originalVideos: [{ sourceId: "a", name: null }],
    });
  });

  it("exports nothing while no video has a subtitle", () => {
    expect(presentSubtitlesBar([B], false)).toMatchObject({
      canImport: true,
      canExport: false,
    });
  });

  it("lists each video for an import, and each one that has a subtitle for an export", () => {
    expect(presentSubtitlesBar([A, B, C], false)).toEqual({
      canImport: true,
      importFrom: { kind: "menu", videos: [A, B, C] },
      canExport: true,
      originalVideos: [
        { sourceId: "a", name: "a.mp4" },
        { sourceId: "c", name: "c.mp4" },
      ],
    });
  });

  it("names the only video with a subtitle when the timeline has another video", () => {
    expect(presentSubtitlesBar([A, B], false).originalVideos).toEqual([
      { sourceId: "a", name: "a.mp4" },
    ]);
  });

  it("disables the two buttons while a task runs, and keeps the form of the bar", () => {
    expect(presentSubtitlesBar([A, B], true)).toEqual({
      ...presentSubtitlesBar([A, B], false),
      canImport: false,
      canExport: false,
    });
  });
});

describe("nameParts", () => {
  it("keeps the end of a long name, and does not divide a short one", () => {
    expect(nameParts("short name.mp4")).toEqual(["short name.mp4", ""]);
    const long = `${"interview ".repeat(6)}2026-12-23 part 2.mp4`;
    const [start, end] = nameParts(long);
    expect(start + end).toBe(long);
    expect(end).toBe("-23 part 2.mp4");
  });

  it("divides no character that needs two code units", () => {
    const long = "🎬".repeat(40);
    const [start, end] = nameParts(long);
    expect(start + end).toBe(long);
    expect(Array.from(end)).toHaveLength(14);
    expect(end.startsWith("🎬")).toBe(true);
  });
});
