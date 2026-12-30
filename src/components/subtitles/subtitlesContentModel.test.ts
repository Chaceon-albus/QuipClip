/** What the subtitle window shows below its bar (ADR 111, "The four states"). */

import { describe, expect, it } from "vitest";
import {
  SUBTITLES_RECOGNITION_STEPS,
  type SubtitleVideo,
  type SubtitlesRecognition,
} from "@/features/speech/subtitlesWindow";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import {
  presentSubtitlesContent,
  RECOGNITION_STEP_KEYS,
  type SubtitlesContentFacts,
} from "./subtitlesContentModel";

const video = (sourceId: string, canRecognize: boolean): SubtitleVideo => ({
  sourceId,
  name: `${sourceId}.mp4`,
  hasSubtitles: false,
  canRecognize,
});
const RECOGNITION: SubtitlesRecognition = {
  name: "a.mp4",
  step: "recognizing",
  percent: 41,
};

/** The content of a window with one video that has no subtitle, with the changes `facts`. */
const contentOf = (facts: Partial<SubtitlesContentFacts> = {}) =>
  presentSubtitlesContent({
    phase: "list",
    rowCount: 0,
    videos: [video("a", true)],
    recognition: null,
    ...facts,
  });

const GUIDE = {
  kind: "guide",
  key: "subtitlesWindow.guide.recognize",
  offersRecognition: true,
};

describe("presentSubtitlesContent", () => {
  it("shows nothing before the first answer, and a text after a read that failed", () => {
    expect(contentOf({ phase: "loading" })).toEqual({ kind: "loading" });
    expect(contentOf({ phase: "loading", recognition: RECOGNITION })).toEqual({
      kind: "loading",
    });
    expect(contentOf({ phase: "unread" })).toEqual({
      kind: "text",
      key: "subtitlesWindow.readFailed",
    });
  });

  it("shows nothing while it does not know whether a recognition runs, but keeps a list with rows", () => {
    expect(contentOf({ recognition: "unknown" })).toEqual({ kind: "loading" });
    expect(contentOf({ recognition: "unknown", rowCount: 1 })).toEqual({
      kind: "rows",
    });
    expect(contentOf({ recognition: "unknown", videos: [] })).toEqual({
      kind: "text",
      key: "subtitlesWindow.empty.noVideo",
    });
  });

  it("asks for a file while the timeline has no clip", () => {
    const text = { kind: "text", key: "subtitlesWindow.empty.noVideo" };
    expect(contentOf({ videos: [] })).toEqual(text);
    // The clips of the file can go while its recognition still runs.
    expect(contentOf({ videos: [], recognition: RECOGNITION })).toEqual(text);
  });

  it("offers a recognition while one of the videos has audio", () => {
    expect(contentOf()).toEqual(GUIDE);
    expect(contentOf({ videos: [video("a", false), video("b", true)] })).toEqual(GUIDE);
    expect(contentOf({ videos: [video("a", false), video("b", false)] })).toEqual({
      kind: "guide",
      key: "subtitlesWindow.guide.noAudio",
      offersRecognition: false,
    });
  });

  it("shows the recognition that runs in the place of the guide, and keeps a list with rows", () => {
    expect(contentOf({ recognition: RECOGNITION })).toEqual({
      kind: "progress",
      recognition: RECOGNITION,
    });
    for (const recognition of [null, RECOGNITION]) {
      expect(contentOf({ rowCount: 1, recognition })).toEqual({ kind: "rows" });
    }
  });
});

describe("the catalogs", () => {
  it.each([
    ["en", en],
    ["zh-CN", zhCN],
  ] as const)(
    "have another title for each step of a recognition in %s",
    (_, catalog) => {
      const titles = SUBTITLES_RECOGNITION_STEPS.map((step) => {
        expect(RECOGNITION_STEP_KEYS[step]).toBe(`subtitlesWindow.recognition.${step}`);
        return catalog.subtitlesWindow.recognition[step];
      });
      expect(new Set(titles).size).toBe(titles.length);
    },
  );
});
