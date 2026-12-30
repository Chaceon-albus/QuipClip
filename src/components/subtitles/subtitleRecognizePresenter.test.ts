/**
 * The notice when the main window did not open its Recognize Speech dialog (ADR 111, ADR 011), and a
 * message in both catalogs for each reason.
 */

import { describe, expect, it } from "vitest";
import {
  SUBTITLE_RECOGNIZE_BLOCKS,
  SUBTITLES_WINDOW_FAILURE_CODES,
} from "@/features/speech/subtitlesWindow";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import { presentSubtitleRecognizeFailure } from "./subtitleRecognizePresenter";
import type {
  ShownRecognizeBlock,
  SubtitleRecognizeFailure,
} from "./subtitlesWindowController";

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

const SHOWN_BLOCKS = SUBTITLE_RECOGNIZE_BLOCKS.filter(
  (reason): reason is ShownRecognizeBlock => reason !== "notRunning",
);

describe("presentSubtitleRecognizeFailure", () => {
  it("gives one sentence for each refusal", () => {
    expect(
      SHOWN_BLOCKS.map((reason) =>
        presentSubtitleRecognizeFailure({ step: "refused", reason }),
      ),
    ).toEqual(
      [
        "subtitleRecognizeError.busy",
        "subtitleVideoBlock.notOnTimeline",
        "subtitleRecognizeError.noAudio",
      ].map((key) => ({
        tone: "failure",
        title: null,
        texts: [{ key }],
        path: null,
        detail: null,
      })),
    );
  });

  it("gives a title, the message and the diagnostic for a request that failed", () => {
    expect(
      presentSubtitleRecognizeFailure({
        step: "request",
        code: "noAnswer",
        detail: "why",
      }),
    ).toMatchObject({
      title: { key: "subtitleRecognizeError.title" },
      texts: [{ key: "subtitleRequestError.noAnswer" }],
      detail: "why",
    });
    expect(
      presentSubtitleRecognizeFailure({ step: "work", detail: null }),
    ).toMatchObject({
      title: { key: "subtitleRecognizeError.unconfirmed" },
      texts: [{ key: "subtitleRequestError.workFailed" }],
      detail: null,
    });
  });

  it("does not say that the dialog is closed when only the answer got lost", () => {
    expect(
      presentSubtitleRecognizeFailure({
        step: "request",
        code: "invalidResponse",
        detail: null,
      }),
    ).toMatchObject({
      title: { key: "subtitleRecognizeError.unconfirmed" },
      texts: [{ key: "subtitleRequestError.invalidResponse" }],
    });
    expect(presentSubtitleRecognizeFailure({ step: "wait" })).toMatchObject({
      title: { key: "subtitleRecognizeError.unconfirmed" },
      texts: [{ key: "subtitleRequestError.noAnswer" }],
      detail: null,
    });
  });

  it.each([
    ["en", en],
    ["zh-CN", zhCN],
  ] as const)("has a message for each reason in %s", (_, catalog) => {
    const failures: readonly SubtitleRecognizeFailure[] = [
      ...SHOWN_BLOCKS.map((reason) => ({ step: "refused" as const, reason })),
      ...SUBTITLES_WINDOW_FAILURE_CODES.map((code) => ({
        step: "request" as const,
        code,
        detail: null,
      })),
      { step: "wait" },
      { step: "work", detail: null },
    ];
    for (const failure of failures) {
      const { title, texts } = presentSubtitleRecognizeFailure(failure);
      for (const text of title === null ? texts : [title, ...texts]) {
        expect(messageAt(catalog, text.key), text.key).toEqual(expect.any(String));
      }
    }
  });
});
