/**
 * The notice of an edit that changed nothing (ADR 095, ADR 011), and a message in both catalogs for each
 * reason.
 */

import { describe, expect, it } from "vitest";
import { MAX_CUE_TEXT_CHARACTERS } from "@/features/speech/subtitles/text";
import { SUBTITLES_WINDOW_FAILURE_CODES } from "@/features/speech/subtitlesWindow";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import { presentSubtitleEditFailure } from "./subtitleEditPresenter";
import type { SubtitleEditFailure } from "./subtitlesWindowController";

/** The message of `key` in a catalog, or undefined when the catalog has none. */
function messageAt(catalog: object, key: string): unknown {
  return key
    .split(".")
    .reduce<unknown>(
      (node, part) =>
        typeof node === "object" && node !== null
          ? (node as Record<string, unknown>)[part]
          : undefined,
      catalog,
    );
}

const REASONS = ["gone", "tooLong", "busy", "recognitionRuns"] as const;

describe("presentSubtitleEditFailure", () => {
  it.each(REASONS)("gives one sentence for %s", (step) => {
    expect(presentSubtitleEditFailure({ step })).toEqual({
      tone: "failure",
      title: null,
      texts: [{ key: `subtitleEditError.${step}` }],
      path: null,
      detail: null,
    });
  });

  it("says that the change failed only when the main window did not take the request", () => {
    for (const code of SUBTITLES_WINDOW_FAILURE_CODES) {
      expect(
        presentSubtitleEditFailure({ step: "request", code, detail: "why" }),
        code,
      ).toMatchObject({
        title: {
          key:
            code === "noAnswer"
              ? "subtitleEditError.title"
              : "subtitleEditError.unconfirmed",
        },
        texts: [{ key: `subtitleRequestError.${code}` }],
        detail: "why",
      });
    }
    expect(presentSubtitleEditFailure({ step: "work", detail: null })).toMatchObject({
      title: { key: "subtitleEditError.unconfirmed" },
      texts: [{ key: "subtitleRequestError.workFailed" }],
      detail: null,
    });
  });
});

describe("the catalogs", () => {
  const failures: readonly SubtitleEditFailure[] = [
    ...REASONS.map((step) => ({ step })),
    ...SUBTITLES_WINDOW_FAILURE_CODES.map((code) => ({
      step: "request" as const,
      code,
      detail: null,
    })),
    { step: "work", detail: null },
  ];

  it.each([
    ["en", en],
    ["zh-CN", zhCN],
  ] as const)("have a message for each reason in %s", (_, catalog) => {
    for (const failure of failures) {
      const { title, texts } = presentSubtitleEditFailure(failure);
      for (const text of title === null ? texts : [title, ...texts]) {
        expect(messageAt(catalog, text.key), text.key).toEqual(expect.any(String));
      }
    }
    expect(messageAt(catalog, "subtitleEditError.tooLong")).toContain(
      new Intl.NumberFormat("en").format(MAX_CUE_TEXT_CHARACTERS),
    );
  });
});
