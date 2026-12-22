/** The state model of the Save Subtitles dialog (ADR 091, "Save Subtitles"). */

import { describe, expect, it, vi } from "vitest";
import type { SubtitleSaveResult } from "@/features/speech/subtitles/client";
import type { SaveSubtitlesRequest } from "@/features/speech/subtitles/types";
import {
  createSaveSubtitlesDialog,
  createSaveSubtitlesDialogStore,
  isSaveSubtitlesDialogOpen,
} from "./saveSubtitlesDialogController";
import type { SubtitledVideo } from "./saveSubtitlesModel";
import { testImported, testResult } from "./speechTestSupport";

/** A video of the source `sourceId` with one cue whose text is the id. */
function videoOf(sourceId: string): SubtitledVideo {
  const name = `${sourceId.toLowerCase()}.mp4`;
  return {
    sourceId,
    name,
    result: testResult(testImported(`/${name}`, 10, 1), {
      cues: [{ startMs: 0, endMs: 1000, text: sourceId }],
    }),
    formatStartTime: null,
  };
}

const requestOf = (sourceId: string): SaveSubtitlesRequest => ({
  cues: [{ startMs: 0, endMs: 1000, text: sourceId }],
  suggestedName: `${sourceId.toLowerCase()}.srt`,
});

const OPEN = {
  kind: "open",
  form: "originalVideo",
  sourceId: null,
  saving: false,
  failure: null,
} as const;

function harness(
  options: { supported?: boolean; videos?: readonly SubtitledVideo[] } = {},
) {
  let videos = options.videos ?? [videoOf("A"), videoOf("B")];
  const answers: {
    resolve: (answer: SubtitleSaveResult) => void;
    reject: (error: unknown) => void;
  }[] = [];
  const save = vi.fn(
    (_request: SaveSubtitlesRequest) =>
      new Promise<SubtitleSaveResult>((resolve, reject) => {
        answers.push({ resolve, reject });
      }),
  );
  const store = createSaveSubtitlesDialogStore();
  const dialog = createSaveSubtitlesDialog({
    store,
    isSupported: () => options.supported ?? true,
    readVideos: () => videos,
    save,
  });
  return {
    dialog,
    save,
    answers,
    phase: () => store.getState().phase,
    isOpen: () => isSaveSubtitlesDialogOpen(store.getState()),
    setVideos: (next: readonly SubtitledVideo[]) => {
      videos = next;
    },
  };
}

describe("the open of the dialog", () => {
  it("selects the first video, or the video of the caller", () => {
    const h = harness();
    expect(h.isOpen()).toBe(false);
    h.dialog.open();
    expect(h.phase()).toEqual(OPEN);
    expect(h.isOpen()).toBe(true);
    h.dialog.close();
    expect(h.phase()).toEqual({ kind: "closed" });
    h.dialog.open("B");
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B" });
    // An open while the dialog is open changes nothing.
    h.dialog.open("A");
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B" });
  });

  it("does nothing when no video has a subtitle: the native menu keeps its item enabled", () => {
    const h = harness({ videos: [] });
    h.dialog.open();
    h.dialog.open("A");
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("does nothing for a video that has no subtitle, also when another video has one", () => {
    const h = harness();
    h.dialog.open("C");
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("does nothing on a target with no speech recognition", () => {
    const h = harness({ supported: false });
    h.dialog.open();
    expect(h.phase()).toEqual({ kind: "closed" });
  });
});

describe("Save", () => {
  it("sends the first video with no choice, and the chosen video after a choice", () => {
    const first = harness();
    first.dialog.open();
    void first.dialog.save();
    expect(first.save.mock.calls).toEqual([[requestOf("A")]]);

    const second = harness();
    second.dialog.open();
    second.dialog.chooseVideo("B");
    expect(second.phase()).toEqual({ ...OPEN, sourceId: "B" });
    void second.dialog.save();
    expect(second.save.mock.calls).toEqual([[requestOf("B")]]);
  });

  it("closes the dialog after a save", async () => {
    const h = harness();
    h.dialog.open("B");
    const saved = h.dialog.save();
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B", saving: true });
    h.answers[0].resolve({ kind: "saved", path: "/work/b.srt" });
    await saved;
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("stays open with nothing new after a cancel of the save dialog of the system", async () => {
    const h = harness();
    h.dialog.open("B");
    const saved = h.dialog.save();
    h.answers[0].resolve({ kind: "canceled" });
    await saved;
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B" });
  });

  it("stays open with the failure, and the next save removes it", async () => {
    const h = harness();
    h.dialog.open("B");
    const failure = { code: "writeFailed", detail: "disk full" } as const;
    const saved = h.dialog.save();
    h.answers[0].resolve({ kind: "failed", failure });
    await saved;
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B", failure });
    const again = h.dialog.save();
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B", saving: true });
    h.answers[1].resolve({ kind: "canceled" });
    await again;
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B" });
  });

  it("shows a call that throws as an unknown failure", async () => {
    const h = harness();
    h.dialog.open();
    const saved = h.dialog.save();
    h.answers[0].reject(new Error("lost"));
    await saved;
    expect(h.phase()).toEqual({
      ...OPEN,
      failure: { code: "unknown", detail: null },
    });
  });

  it("does nothing while a save runs: no second save, no choice and no close", async () => {
    const h = harness();
    h.dialog.open("B");
    const saved = h.dialog.save();
    await h.dialog.save();
    h.dialog.chooseVideo("A");
    h.dialog.close();
    expect(h.save).toHaveBeenCalledTimes(1);
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B", saving: true });
    // So a failure always has the dialog that shows it.
    const failure = { code: "permissionDenied", detail: null } as const;
    h.answers[0].resolve({ kind: "failed", failure });
    await saved;
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B", failure });
    h.dialog.close();
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("does nothing while the dialog is closed, and when no video has a subtitle now", async () => {
    const h = harness();
    await h.dialog.save();
    h.dialog.chooseVideo("A");
    expect(h.phase()).toEqual({ kind: "closed" });
    h.dialog.open();
    h.setVideos([]);
    await h.dialog.save();
    expect(h.save).not.toHaveBeenCalled();
    expect(h.phase()).toEqual(OPEN);
  });

  it("saves no other video when the chosen one left the list", async () => {
    const h = harness();
    h.dialog.open();
    h.dialog.chooseVideo("B");
    h.setVideos([videoOf("A")]);
    await h.dialog.save();
    expect(h.save).not.toHaveBeenCalled();
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B" });
  });

  it("forgets the failure at the close", async () => {
    const h = harness();
    h.dialog.open();
    const saved = h.dialog.save();
    h.answers[0].resolve({
      kind: "failed",
      failure: { code: "invalidRequest", detail: null },
    });
    await saved;
    h.dialog.close();
    h.dialog.open();
    expect(h.phase()).toEqual(OPEN);
  });
});
