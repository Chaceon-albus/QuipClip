/** The buttons of the bar of the subtitle window (ADR 091, ADR 094, ADR 111). */

import { describe, expect, it } from "vitest";
import type { SubtitleVideo } from "@/features/speech/subtitlesWindow";
import {
  canGoToCurrentTime,
  nameParts,
  presentSubtitlesBar,
} from "./subtitlesBarModel";

const video = (
  sourceId: string,
  hasSubtitles: boolean,
  canRecognize = true,
): SubtitleVideo => ({
  sourceId,
  name: `${sourceId}.mp4`,
  hasSubtitles,
  canRecognize,
});

const A = video("a", true);
const B = video("b", false);
const C = video("c", true);

describe("presentSubtitlesBar", () => {
  it("offers nothing with no video", () => {
    expect(presentSubtitlesBar([], false)).toEqual({
      canRecognize: false,
      canImport: false,
      videoChoice: null,
      canExport: false,
      originalVideos: [],
    });
  });

  it("acts on the one video with a click, and shows no name in the export menu", () => {
    expect(presentSubtitlesBar([A], false)).toEqual({
      canRecognize: true,
      canImport: true,
      videoChoice: { kind: "video", video: A },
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

  it("offers a recognition while a video has an audio track, also when it has subtitles", () => {
    const silent = video("d", true, false);
    expect(presentSubtitlesBar([silent], false)).toMatchObject({
      canRecognize: false,
      canImport: true,
    });
    // The menu also has the video with no audio. Its item is disabled.
    expect(presentSubtitlesBar([silent, A], false)).toMatchObject({
      canRecognize: true,
      videoChoice: { kind: "menu", videos: [silent, A] },
    });
  });

  it("lists each video for an import, and each one that has a subtitle for an export", () => {
    expect(presentSubtitlesBar([A, B, C], false)).toEqual({
      canRecognize: true,
      canImport: true,
      videoChoice: { kind: "menu", videos: [A, B, C] },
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

  it("disables the three buttons while a task runs, and keeps the form of the bar", () => {
    expect(presentSubtitlesBar([A, B], true)).toEqual({
      ...presentSubtitlesBar([A, B], false),
      canRecognize: false,
      canImport: false,
      canExport: false,
    });
  });
});

describe("canGoToCurrentTime", () => {
  const away = { current: 0, follows: false, field: null };

  it("is true while the user reads another place than the current subtitle", () => {
    expect(canGoToCurrentTime(away)).toBe(true);
  });

  it("is false while the list follows, with no current subtitle, and while a field is open", () => {
    expect(canGoToCurrentTime({ ...away, follows: true })).toBe(false);
    expect(canGoToCurrentTime({ ...away, current: null })).toBe(false);
    expect(canGoToCurrentTime({ ...away, field: {} })).toBe(false);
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
