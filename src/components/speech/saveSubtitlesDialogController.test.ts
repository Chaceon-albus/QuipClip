/** The state model of the Save Subtitles dialog (ADR 091, "Save Subtitles"). */

import { describe, expect, it, vi } from "vitest";
import type { PieceStartsResult } from "@/features/speech/pieceStarts/client";
import type { PieceStartsRequest } from "@/features/speech/pieceStarts/types";
import type { ExportedSubtitles } from "@/features/speech/result/unexported";
import type { SubtitleSaveResult } from "@/features/speech/subtitles/client";
import type { SaveSubtitlesRequest } from "@/features/speech/subtitles/types";
import {
  createSaveSubtitlesDialog,
  createSaveSubtitlesDialogStore,
  isSaveSubtitlesDialogOpen,
} from "./saveSubtitlesDialogController";
import type { EditedVideoChoice, SaveSubtitlesOffer } from "./saveSubtitlesModel";
import { pts, testPreset, testVideo } from "./speechTestSupport";

/** The request of Original video for the video `testVideo(sourceId)`. */
const requestOf = (sourceId: string): SaveSubtitlesRequest => ({
  format: "srt",
  cues: [{ startMs: 0, endMs: 1000, text: sourceId }],
  suggestedName: `${sourceId.toLowerCase()}.srt`,
});

/** The read of the settings runs, so the dialog cannot offer the edited video. */
const LOADING: EditedVideoChoice = {
  kind: "blocked",
  reason: "loadingSettings",
  videosWithoutSubtitles: 0,
};

const SCOPE: PieceStartsRequest = {
  sources: [],
  pieces: [
    { sourceId: "A", inPts: pts("0"), outPts: pts("2000") },
    { sourceId: "A", inPts: pts("5000"), outPts: pts("7000") },
  ],
  segmentCount: 2,
  preset: testPreset(),
};

/** The subtitles that the file of `readyWith(text)` has. */
const exportedOf = (text: string): readonly ExportedSubtitles[] => [
  { result: testVideo(text).result, covered: new Set() },
];

/** An edited video of two pieces, with one part whose text is `text` in the second one. */
const readyWith = (text: string): EditedVideoChoice => ({
  kind: "ready",
  scope: SCOPE,
  parts: [
    { text, firstPiece: 1, startInPieceMs: 100, lastPiece: 1, endInPieceMs: 900 },
  ],
  exported: exportedOf(text),
  videosWithoutSubtitles: 0,
});

/** The starts of the two pieces of `SCOPE`. */
const STARTS: PieceStartsResult = { kind: "starts", starts: [0, 2.0005] };

/** The request of `readyWith(text)` with `STARTS`. */
const editedRequestOf = (text: string): SaveSubtitlesRequest => ({
  format: "srt",
  cues: [{ startMs: 2101, endMs: 2901, text }],
  suggestedName: "talk.srt",
});

/** The dialog after an open. */
const OPEN = {
  kind: "open",
  form: null,
  sourceId: "A",
  fromRecognition: false,
  saving: null,
  failure: null,
} as const;
/** The dialog after the end of a recognition of the video `B` opened it. */
const OPENED_B = { ...OPEN, sourceId: "B", fromRecognition: true } as const;
/** The dialogs above from the start of a save on: the store keeps the form of the save. */
const EDITED = { ...OPEN, form: "editedVideo" } as const;
const ORIGINAL_B = { ...OPENED_B, form: "originalVideo" } as const;
/** The dialog with the video `B` chosen in the list. */
const OPEN_B = { ...OPEN, form: "originalVideo", sourceId: "B" } as const;

/** The calls of a function that answers when the test says so. */
function answers<Request, Answer>() {
  const settle: {
    resolve: (answer: Answer) => void;
    reject: (error: unknown) => void;
  }[] = [];
  const call = vi.fn(
    (_request: Request) =>
      new Promise<Answer>((resolve, reject) => {
        settle.push({ resolve, reject });
      }),
  );
  return { call, settle };
}

function harness(
  options: { supported?: boolean; offer?: Partial<SaveSubtitlesOffer> } = {},
) {
  let offer: SaveSubtitlesOffer = {
    editedVideo: LOADING,
    videos: [testVideo("A"), testVideo("B")],
    ...options.offer,
  };
  let name = "talk.srt";
  const starts = answers<PieceStartsRequest, PieceStartsResult>();
  const files = answers<SaveSubtitlesRequest, SubtitleSaveResult>();
  const loadSettings = vi.fn();
  const readOffer = vi.fn(() => offer);
  const noteExport = vi.fn((_exported: readonly ExportedSubtitles[]) => undefined);
  const store = createSaveSubtitlesDialogStore();
  const dialog = createSaveSubtitlesDialog({
    store,
    isSupported: () => options.supported ?? true,
    loadSettings,
    readOffer,
    readEditedVideoName: () => name,
    readStarts: starts.call,
    save: files.call,
    noteExport,
  });
  return {
    dialog,
    noteExport,
    loadSettings,
    readOffer,
    readStarts: starts.call,
    starts: starts.settle,
    save: files.call,
    files: files.settle,
    phase: () => store.getState().phase,
    isOpen: () => isSaveSubtitlesDialogOpen(store.getState()),
    setOffer: (next: Partial<SaveSubtitlesOffer>) => {
      offer = { ...offer, ...next };
    },
    /** As `setOffer`, for a change that comes from the results of the page. */
    changeResults: (next: Partial<SaveSubtitlesOffer>) => {
      const before = offer;
      offer = { ...offer, ...next };
      dialog.resultsChanged(before, offer);
    },
    setName: (next: string) => {
      name = next;
    },
  };
}

/** A harness whose page can save the edited video, with the dialog open. */
function editedHarness() {
  const h = harness({ offer: { editedVideo: readyWith("one") } });
  h.dialog.open();
  return h;
}

describe("the open of the dialog", () => {
  it("selects the first video, or the video of the caller, with no choice of a form", () => {
    const h = harness();
    expect(h.isOpen()).toBe(false);
    h.dialog.open();
    expect(h.phase()).toEqual(OPEN);
    expect(h.isOpen()).toBe(true);
    h.dialog.close();
    expect(h.phase()).toEqual({ kind: "closed" });
    h.dialog.open("B");
    expect(h.phase()).toEqual({ ...OPENED_B });
    // An open while the dialog is open changes nothing.
    h.dialog.open("A");
    expect(h.phase()).toEqual({ ...OPENED_B });
  });

  it("keeps its video when a recognition behind the editor gives another first video (ADR 110)", () => {
    const h = harness({ offer: { videos: [testVideo("B")] } });
    h.dialog.open();
    expect(h.phase()).toEqual({ ...OPEN, sourceId: "B" });
    h.setOffer({ videos: [testVideo("A"), testVideo("B")] });
    void h.dialog.save();
    expect(h.save.mock.calls).toEqual([[requestOf("B")]]);
  });

  it("forgets the choice of the last open", () => {
    const h = harness();
    h.dialog.open();
    h.dialog.chooseVideo("B");
    h.dialog.close();
    h.dialog.open();
    expect(h.phase()).toEqual(OPEN);
  });

  it("reads the settings when it opens, and not when it does not open", () => {
    const h = harness();
    h.dialog.open("C");
    expect(h.loadSettings).not.toHaveBeenCalled();
    h.dialog.open();
    h.dialog.open();
    expect(h.loadSettings).toHaveBeenCalledTimes(1);
  });

  it("does nothing when no video has a subtitle: the native menu keeps its item enabled", () => {
    const h = harness({ offer: { videos: [] } });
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
    expect(h.loadSettings).not.toHaveBeenCalled();
  });
});

describe("a change of the results while the dialog is open (ADR 110)", () => {
  const NO_CUE: EditedVideoChoice = {
    kind: "blocked",
    reason: "noSubtitles",
    videosWithoutSubtitles: 1,
  };

  it("keeps Original video selected when it enables Edited video, which the user can choose", () => {
    const h = harness({ offer: { editedVideo: NO_CUE } });
    h.dialog.open();
    h.changeResults({ editedVideo: readyWith("one") });
    expect(h.phase()).toEqual({ ...OPEN, form: "originalVideo" });
    void h.dialog.save();
    expect(h.save.mock.calls).toEqual([[requestOf("A")]]);

    const other = harness({ offer: { editedVideo: NO_CUE } });
    other.dialog.open();
    other.changeResults({ editedVideo: readyWith("one") });
    other.dialog.chooseForm("editedVideo");
    void other.dialog.save();
    expect(other.readStarts).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["with no choice", () => {}],
    [
      "after a choice",
      (h: ReturnType<typeof harness>) => h.dialog.chooseForm("editedVideo"),
    ],
  ])(
    "selects Original video when it disables Edited video, and does not go back %s",
    (_name, choose) => {
      const h = editedHarness();
      choose(h);
      h.changeResults({ editedVideo: NO_CUE });
      h.changeResults({ editedVideo: readyWith("two") });
      void h.dialog.save();
      expect(h.save.mock.calls).toEqual([[requestOf("A")]]);
    },
  );

  it("keeps Edited video selected, and the end of the read of the settings still selects it", () => {
    const h = editedHarness();
    h.changeResults({ editedVideo: readyWith("two") });
    expect(h.phase()).toEqual(OPEN);

    const loading = harness();
    loading.dialog.open();
    loading.changeResults({ videos: [testVideo("A")] });
    loading.setOffer({ editedVideo: readyWith("one") });
    void loading.dialog.save();
    expect(loading.readStarts).toHaveBeenCalledTimes(1);
  });

  it("keeps the form of a save that ends with no file", async () => {
    const h = harness({ offer: { editedVideo: NO_CUE } });
    h.dialog.open();
    const saved = h.dialog.save();
    h.changeResults({ editedVideo: readyWith("one") });
    h.files[0].resolve({ kind: "canceled" });
    await saved;
    void h.dialog.save();
    expect(h.save.mock.calls).toEqual([[requestOf("A")], [requestOf("A")]]);
  });

  it("does nothing while the dialog is closed", () => {
    const h = harness();
    h.changeResults({ editedVideo: readyWith("one") });
    expect(h.phase()).toEqual({ kind: "closed" });
  });
});

describe("Save of the original video", () => {
  it("sends the first video with no choice, and the chosen video after a choice", () => {
    const first = harness();
    first.dialog.open();
    void first.dialog.save();
    expect(first.save.mock.calls).toEqual([[requestOf("A")]]);

    const second = harness();
    second.dialog.open();
    second.dialog.chooseVideo("B");
    expect(second.phase()).toEqual(OPEN_B);
    void second.dialog.save();
    expect(second.save.mock.calls).toEqual([[requestOf("B")]]);
  });

  it("asks for no starts, also when the edited video is enabled", () => {
    const h = editedHarness();
    h.dialog.chooseForm("originalVideo");
    expect(h.phase()).toEqual({ ...OPEN, form: "originalVideo" });
    void h.dialog.save();
    expect(h.readStarts).not.toHaveBeenCalled();
    expect(h.save.mock.calls).toEqual([[requestOf("A")]]);
  });

  it("closes the dialog after a save", async () => {
    const h = harness();
    h.dialog.open("B");
    const saved = h.dialog.save();
    expect(h.phase()).toEqual({ ...ORIGINAL_B, saving: "file" });
    h.files[0].resolve({ kind: "saved", path: "/work/b.srt" });
    await saved;
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("stays open with nothing new after a cancel of the save dialog of the system", async () => {
    const h = harness();
    h.dialog.open("B");
    const saved = h.dialog.save();
    h.files[0].resolve({ kind: "canceled" });
    await saved;
    expect(h.phase()).toEqual(ORIGINAL_B);
  });

  it("stays open with the failure, and the next save removes it", async () => {
    const h = harness();
    h.dialog.open("B");
    const failure = { code: "writeFailed", detail: "disk full" } as const;
    const saved = h.dialog.save();
    h.files[0].resolve({ kind: "failed", failure });
    await saved;
    expect(h.phase()).toEqual({
      ...ORIGINAL_B,
      failure: { step: "file", ...failure },
    });
    const again = h.dialog.save();
    expect(h.phase()).toEqual({ ...ORIGINAL_B, saving: "file" });
    h.files[1].resolve({ kind: "canceled" });
    await again;
    expect(h.phase()).toEqual(ORIGINAL_B);
  });

  it("shows a call that throws as an unknown failure", async () => {
    const h = harness();
    h.dialog.open();
    const saved = h.dialog.save();
    h.files[0].reject(new Error("lost"));
    await saved;
    expect(h.phase()).toEqual({
      ...OPEN,
      form: "originalVideo",
      failure: { step: "file", code: "unknown", detail: null },
    });
  });

  it("does nothing while a save runs: no second save, no choice and no close", async () => {
    const h = harness();
    h.dialog.open("B");
    const saved = h.dialog.save();
    await h.dialog.save();
    h.dialog.chooseVideo("A");
    h.dialog.chooseForm("editedVideo");
    h.dialog.close();
    expect(h.save).toHaveBeenCalledTimes(1);
    expect(h.phase()).toEqual({ ...ORIGINAL_B, saving: "file" });
    // So a failure always has the dialog that shows it.
    const failure = { code: "permissionDenied", detail: null } as const;
    h.files[0].resolve({ kind: "failed", failure });
    await saved;
    expect(h.phase()).toEqual({
      ...ORIGINAL_B,
      failure: { step: "file", ...failure },
    });
    h.dialog.close();
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("does nothing while the dialog is closed, and when no video has a subtitle now", async () => {
    const h = harness();
    await h.dialog.save();
    h.dialog.chooseVideo("A");
    h.dialog.chooseForm("editedVideo");
    expect(h.phase()).toEqual({ kind: "closed" });
    h.dialog.open();
    h.setOffer({ videos: [] });
    await h.dialog.save();
    expect(h.save).not.toHaveBeenCalled();
    expect(h.phase()).toEqual(OPEN);
  });

  it("saves no other video when the chosen one left the list", async () => {
    const h = harness();
    h.dialog.open();
    h.dialog.chooseVideo("B");
    h.setOffer({ videos: [testVideo("A")] });
    await h.dialog.save();
    expect(h.save).not.toHaveBeenCalled();
    expect(h.phase()).toEqual(OPEN_B);
  });

  it("forgets the failure at the close", async () => {
    const h = harness();
    h.dialog.open();
    const saved = h.dialog.save();
    h.files[0].resolve({
      kind: "failed",
      failure: { code: "invalidRequest", detail: null },
    });
    await saved;
    h.dialog.close();
    h.dialog.open();
    expect(h.phase()).toEqual(OPEN);
  });
});

describe("the report of a written file (ADR 095)", () => {
  it("comes after a save only, and not after a cancel or a failure", async () => {
    const h = harness();
    h.dialog.open("B");
    for (const answer of [
      { kind: "canceled" },
      { kind: "failed", failure: { code: "writeFailed", detail: null } },
    ] as const) {
      const ended = h.dialog.save();
      h.files[h.files.length - 1].resolve(answer);
      await ended;
    }
    expect(h.noteExport).not.toHaveBeenCalled();
    const saved = h.dialog.save();
    expect(h.noteExport).not.toHaveBeenCalled();
    h.files[2].resolve({ kind: "saved", path: "/work/b.srt" });
    await saved;
    expect(h.noteExport.mock.calls).toEqual([
      [[{ result: testVideo("B").result, covered: null }]],
    ]);
  });

  it("has the subtitles from the start of the save, for each form", async () => {
    const h = editedHarness();
    const edited = h.dialog.save();
    // An edit comes while the save runs.
    h.setOffer({ editedVideo: readyWith("two") });
    h.starts[0].resolve(STARTS);
    await vi.waitFor(() => {
      expect(h.files).toHaveLength(1);
    });
    h.files[0].resolve({ kind: "saved", path: "/work/talk.srt" });
    await edited;
    expect(h.noteExport.mock.calls).toEqual([[exportedOf("one")]]);

    const video = testVideo("A");
    h.setOffer({ videos: [video] });
    h.dialog.open();
    h.dialog.chooseForm("originalVideo");
    const original = h.dialog.save();
    h.setOffer({ videos: [testVideo("A")] });
    h.files[1].resolve({ kind: "saved", path: "/work/a.srt" });
    await original;
    expect(h.noteExport.mock.calls[1][0][0].result).toBe(video.result);
  });
});

describe("Save of the edited video", () => {
  it("reads the starts of the pieces, sends the cues with the times of the export, and closes", async () => {
    const h = editedHarness();
    const saved = h.dialog.save();
    expect(h.phase()).toEqual({ ...EDITED, saving: "starts" });
    expect(h.readStarts.mock.calls).toEqual([[SCOPE]]);
    expect(h.save).not.toHaveBeenCalled();
    h.starts[0].resolve(STARTS);
    await vi.waitFor(() => {
      expect(h.save.mock.calls).toEqual([[editedRequestOf("one")]]);
    });
    expect(h.phase()).toEqual({ ...EDITED, saving: "file" });
    h.files[0].resolve({ kind: "saved", path: "/work/talk.srt" });
    await saved;
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("is the save with no choice only while the edited video is enabled", () => {
    // The end of the read of the settings changes the selection.
    const h = harness();
    h.dialog.open();
    h.setOffer({ editedVideo: readyWith("one") });
    void h.dialog.save();
    expect(h.readStarts).toHaveBeenCalledTimes(1);
    // The choice of the user is disabled, so the dialog selects Original video.
    const blocked = editedHarness();
    blocked.dialog.chooseForm("editedVideo");
    blocked.setOffer({ editedVideo: LOADING });
    void blocked.dialog.save();
    expect(blocked.readStarts).not.toHaveBeenCalled();
    expect(blocked.save.mock.calls).toEqual([[requestOf("A")]]);
  });

  it("takes all its facts from one read at the click", async () => {
    const h = editedHarness();
    h.readOffer.mockClear();
    void h.dialog.save();
    // The stores change while Rust computes the starts.
    h.setOffer({ editedVideo: readyWith("two"), videos: [] });
    h.setName("other.srt");
    h.starts[0].resolve(STARTS);
    await vi.waitFor(() => {
      expect(h.save.mock.calls).toEqual([[editedRequestOf("one")]]);
    });
    expect(h.readOffer).toHaveBeenCalledTimes(1);
  });

  it("completes when a change of the results disables the edited video while the starts are read (ADR 110)", async () => {
    const h = editedHarness();
    const saved = h.dialog.save();
    h.changeResults({ editedVideo: LOADING });
    expect(h.phase()).toEqual({ ...EDITED, saving: "starts" });
    h.starts[0].resolve(STARTS);
    await vi.waitFor(() => {
      expect(h.save.mock.calls).toEqual([[editedRequestOf("one")]]);
    });
    h.files[0].resolve({ kind: "saved", path: "/work/talk.srt" });
    await saved;
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("does nothing on a second click or on a choice while the starts are read", async () => {
    const h = editedHarness();
    void h.dialog.save();
    await h.dialog.save();
    h.dialog.chooseForm("originalVideo");
    h.dialog.chooseVideo("B");
    expect(h.readStarts).toHaveBeenCalledTimes(1);
    expect(h.phase()).toEqual({ ...EDITED, saving: "starts" });
  });

  it("ignores the starts after a close, and opens no save dialog of the system", async () => {
    const h = editedHarness();
    const saved = h.dialog.save();
    h.dialog.close();
    expect(h.phase()).toEqual({ kind: "closed" });
    h.starts[0].resolve(STARTS);
    await saved;
    expect(h.save).not.toHaveBeenCalled();
    expect(h.phase()).toEqual({ kind: "closed" });
  });

  it("ignores a failure after a close, also in a new open", async () => {
    const h = editedHarness();
    const saved = h.dialog.save();
    h.dialog.close();
    h.dialog.open();
    h.starts[0].resolve({
      kind: "failed",
      failure: { code: "sourceNotFound", detail: null },
    });
    await saved;
    expect(h.phase()).toEqual(OPEN);
  });

  it("does not give the answer of an old save to the save of a new open", async () => {
    const h = editedHarness();
    const old = h.dialog.save();
    h.dialog.close();
    h.dialog.open();
    h.setOffer({ editedVideo: readyWith("two") });
    void h.dialog.save();
    h.starts[0].resolve({ kind: "starts", starts: [0, 99] });
    await old;
    // The new save still waits for its own answer.
    expect(h.save).not.toHaveBeenCalled();
    expect(h.phase()).toEqual({ ...EDITED, saving: "starts" });
    h.starts[1].resolve(STARTS);
    await vi.waitFor(() => {
      expect(h.save.mock.calls).toEqual([[editedRequestOf("two")]]);
    });
  });

  it("does not close the dialog while save_subtitles runs", async () => {
    const h = editedHarness();
    void h.dialog.save();
    h.starts[0].resolve(STARTS);
    await vi.waitFor(() => {
      expect(h.save).toHaveBeenCalled();
    });
    h.dialog.close();
    expect(h.phase()).toEqual({ ...EDITED, saving: "file" });
  });

  it("shows a failure of the starts with its detail, and keeps the choice", async () => {
    const h = editedHarness();
    h.dialog.chooseForm("editedVideo");
    const failure = { code: "ffprobeProcessFailed", detail: "exit code 1" } as const;
    const saved = h.dialog.save();
    h.starts[0].resolve({ kind: "failed", failure });
    await saved;
    expect(h.save).not.toHaveBeenCalled();
    expect(h.phase()).toEqual({
      ...EDITED,
      failure: { step: "starts", ...failure },
    });
    // The next save removes it.
    void h.dialog.save();
    expect(h.phase()).toEqual({ ...EDITED, saving: "starts" });
  });

  it("shows a read of the starts that throws as an unknown failure", async () => {
    const h = editedHarness();
    const saved = h.dialog.save();
    h.starts[0].reject(new Error("lost"));
    await saved;
    expect(h.phase()).toEqual({
      ...EDITED,
      failure: { step: "starts", code: "unknown", detail: null },
    });
  });

  it("shows the refusal of too many cues as a failure of the save", async () => {
    const h = editedHarness();
    const failure = {
      code: "invalidRequest",
      detail: "the request has 100001 cues, more than 100000",
    } as const;
    const saved = h.dialog.save();
    h.starts[0].resolve(STARTS);
    await vi.waitFor(() => {
      expect(h.save).toHaveBeenCalled();
    });
    h.files[0].resolve({ kind: "failed", failure });
    await saved;
    expect(h.phase()).toEqual({ ...EDITED, failure: { step: "file", ...failure } });
  });
});
