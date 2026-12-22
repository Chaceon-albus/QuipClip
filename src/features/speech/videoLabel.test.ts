/** The labels that tell the videos of the timeline apart (ADR 091). */

import { describe, expect, it } from "vitest";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import {
  VIDEO_LABEL_KEYS,
  videoLabelsOf,
  videoLabelText,
  type VideoLabel,
} from "./videoLabel";

/** The labels of the files of `paths`, each one with the name `name` and one clip. */
function labelsOf(name: string, ...paths: string[]): VideoLabel[] {
  const labels = videoLabelsOf({
    clips: paths.map((sourceId) => ({ sourceId })),
    sources: Object.fromEntries(paths.map((path) => [path, { path, fileName: name }])),
  });
  return [...labels.values()];
}

const plain = (name: string): VideoLabel => ({ name, detail: null });
const inFolder = (
  folder: string,
  clipNumber: number | null = null,
  name = "a.mp4",
): VideoLabel => ({ name, detail: { folder, clipNumber } });

describe("the labels of the videos", () => {
  it("have the name of the folder only for a name that is not unique", () => {
    const labels = videoLabelsOf({
      clips: ["A", "B", "C"].map((sourceId) => ({ sourceId })),
      sources: {
        A: { path: "/v/day 1/a.mp4", fileName: "a.mp4" },
        B: { path: "/v/b.mp4", fileName: "b.mp4" },
        C: { path: "/v/day 2/a.mp4", fileName: "a.mp4" },
      },
    });
    expect([...labels]).toEqual([
      ["A", inFolder("day 1")],
      ["B", plain("b.mp4")],
      ["C", inFolder("day 2")],
    ]);
  });

  it("have the number of the first clip when the name of the folder is not unique either", () => {
    expect(labelsOf("a.mp4", "/v/1/a.mp4", "/v/2/a.mp4", "/w/1/a.mp4")).toEqual([
      inFolder("1", 1),
      inFolder("2"),
      inFolder("1", 3),
    ]);
  });

  it("tell two imports of one file that grew apart (ADR 058), and count each clip of the timeline", () => {
    const media = { path: "/v/live.flv", fileName: "live.flv" };
    const labels = videoLabelsOf({
      clips: ["gone", "old", "old", "new", "old"].map((sourceId) => ({ sourceId })),
      // A source with no clip does not count.
      sources: { old: media, new: media, unused: media },
    });
    expect([...labels]).toEqual([
      ["old", inFolder("v", 2, "live.flv")],
      ["new", inFolder("v", 4, "live.flv")],
    ]);
  });

  it("work with the paths of Windows", () => {
    expect(
      labelsOf(
        "a.mp4",
        "C:\\v\\a.mp4",
        "D:\\a.mp4",
        "\\\\?\\E:\\a.mp4",
        "\\\\server\\share\\a.mp4",
        "C:/w/a.mp4",
      ),
    ).toEqual([
      inFolder("v"),
      inFolder("D:\\"),
      inFolder("E:\\"),
      inFolder("share"),
      inFolder("w"),
    ]);
  });

  it("name the root of macOS, and take a backslash as a character of a name there", () => {
    expect(labelsOf("a.mp4", "/a.mp4", "/x\\y/a.mp4")).toEqual([
      inFolder("/"),
      inFolder("x\\y"),
    ]);
  });

  it("compare the two Unicode forms of one name as equal, and keep each name as it is", () => {
    const composed = "が.mp4".normalize("NFC");
    const decomposed = composed.normalize("NFD");
    expect(decomposed).not.toBe(composed);
    const labels = videoLabelsOf({
      clips: [{ sourceId: "A" }, { sourceId: "B" }],
      sources: {
        A: { path: `/1/${composed}`, fileName: composed },
        B: { path: `/2/${decomposed}`, fileName: decomposed },
      },
    });
    expect([...labels.values()]).toEqual([
      inFolder("1", null, composed),
      inFolder("2", null, decomposed),
    ]);
  });
});

describe("the text of a label", () => {
  /** The texts of `labels` with the messages of `catalog`. */
  function textsOf(
    catalog: typeof en | typeof zhCN,
    labels: readonly VideoLabel[],
  ): string[] {
    const messages: Readonly<Record<string, string>> = {
      [VIDEO_LABEL_KEYS.folder]: catalog.videoLabel.folder,
      [VIDEO_LABEL_KEYS.clip]: catalog.videoLabel.clip,
    };
    return labels.map((label) =>
      videoLabelText(label, (key, values) =>
        messages[key].replace(/\{\{(\w+)\}\}/g, (_, name: string) =>
          String(values[name]),
        ),
      ),
    );
  }

  it("names the folder and the clip after the name, in both languages", () => {
    const labels = [plain("a.mp4"), inFolder("day 1"), inFolder("day 1", 3)];
    expect(textsOf(en, labels)).toEqual([
      "a.mp4",
      "a.mp4 (day 1)",
      "a.mp4 (clip 3, day 1)",
    ]);
    expect(textsOf(zhCN, labels)).toEqual([
      "a.mp4",
      "a.mp4（day 1）",
      "a.mp4（第 3 个视频，day 1）",
    ]);
  });

  it("starts with the name in each catalog, because the dialog shortens the name and the rest apart", () => {
    for (const catalog of [en, zhCN]) {
      for (const text of Object.values(catalog.videoLabel)) {
        expect(text.startsWith("{{name}}")).toBe(true);
      }
    }
  });
});
