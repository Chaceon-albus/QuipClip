/**
 * Save Subtitles (ADR 085, "Save Subtitles…"): the test of the result at the start, the request,
 * one save at a time, and the end of a save.
 */

import { describe, expect, it, vi } from "vitest";
import type { RecognitionScope } from "@/features/speech/recognition/types";
import { recognitionAudioKey } from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { SubtitleSaveResult } from "@/features/speech/subtitles/client";
import type { SaveSubtitlesRequest } from "@/features/speech/subtitles/types";
import { recognitionRequestOf } from "./recognitionRequestNow";
import {
  testFacts,
  testPreset,
  testSettings,
  twoClipTimeline,
} from "./speechTestSupport";
import {
  createSubtitleSave,
  createSubtitleSaveStore,
  isSubtitleSaveActive,
  isSubtitleSaveErrorOpen,
  type SubtitleSaveDependencies,
  type SubtitleSaveResultNow,
  type SubtitleSaveState,
} from "./subtitleSaveController";

/** What the test stores hold now: the result, its number and the scope. */
interface Now extends SubtitleSaveResultNow {
  readonly scope: RecognitionScope | null;
}

/** A promise and the function that resolves it. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((onResolve) => {
    resolve = onResolve;
  });
  return { promise, resolve };
}

/** The scope of the request of the test stores, with a preset of the sample rate `audioSampleRate`. */
function scopeOf(audioSampleRate: "source" | 48000 = "source"): RecognitionScope {
  const scope = recognitionRequestOf(
    testFacts(twoClipTimeline(), {
      settings: testSettings([testPreset({ audioSampleRate })]),
    }),
  ).scope;
  if (scope === null) {
    throw new Error("the test stores give no scope");
  }
  return scope;
}

const SCOPE = scopeOf();
/**
 * A scope with another key: its preset asks for 48000 Hz in place of the rate of the source. The
 * sources of the test have 48000 Hz, so the key changes and the rate of the audio does not.
 */
const OTHER_SCOPE = scopeOf(48000);

/** A result of the request of `scope`. Its first cue has a key that the save does not send. */
function resultOf(scope: RecognitionScope = SCOPE): SpeechRecognitionResult {
  return {
    engine: "appleSpeech",
    language: "en",
    audioKey: recognitionAudioKey(scope),
    pieces: [],
    cues: [
      { startMs: 0, endMs: 1500, text: "Hello", extra: true },
      { startMs: 1500, endMs: 3000, text: "two\nlines" },
    ] as SpeechRecognitionResult["cues"],
  };
}

/** A controller over a new store, with `overrides`, and the calls of its save. */
function harness(
  overrides: Partial<SubtitleSaveDependencies> = {},
  now: Now = { result: resultOf(), resultNumber: 1, scope: SCOPE },
) {
  const store = createSubtitleSaveStore();
  const save = vi.fn((request: SaveSubtitlesRequest): Promise<SubtitleSaveResult> =>
    Promise.resolve({
      kind: "saved",
      path: `/work/${request.suggestedName ?? "a.srt"}`,
    }),
  );
  const controller = createSubtitleSave({
    store,
    isSupported: () => true,
    readResult: () => ({ result: now.result, resultNumber: now.resultNumber }),
    readScope: () => now.scope,
    readSuggestedName: () => "talk.srt",
    save,
    ...overrides,
  });
  return { store, save, controller, now };
}

describe("the start of a save", () => {
  it("does nothing on a target other than macOS", async () => {
    const h = harness({ isSupported: () => false });
    await h.controller.start();
    expect(h.save).not.toHaveBeenCalled();
    expect(h.store.getState()).toEqual({ busy: false, failure: null, saved: null });
  });

  it("does nothing with no result", async () => {
    const h = harness({}, { result: null, resultNumber: null, scope: SCOPE });
    await h.controller.start();
    expect(h.save).not.toHaveBeenCalled();
    expect(h.store.getState().busy).toBe(false);
  });

  it("does nothing while the result is not current", async () => {
    // The key of the result is not the key of the request now.
    expect(recognitionAudioKey(OTHER_SCOPE)).not.toBe(recognitionAudioKey(SCOPE));
    for (const scope of [OTHER_SCOPE, null]) {
      const h = harness({}, { result: resultOf(), resultNumber: 1, scope });
      await h.controller.start();
      expect(h.save).not.toHaveBeenCalled();
      expect(h.store.getState().busy).toBe(false);
    }
  });

  it("reads the result and the scope at each start", async () => {
    let scope: RecognitionScope | null = OTHER_SCOPE;
    const h = harness({ readScope: () => scope });
    await h.controller.start();
    expect(h.save).not.toHaveBeenCalled();
    scope = SCOPE;
    await h.controller.start();
    expect(h.save).toHaveBeenCalledTimes(1);
  });

  it("sends the cues with their three keys and the suggested name", async () => {
    const h = harness();
    await h.controller.start();
    expect(h.save).toHaveBeenCalledWith({
      cues: [
        { startMs: 0, endMs: 1500, text: "Hello" },
        { startMs: 1500, endMs: 3000, text: "two\nlines" },
      ],
      suggestedName: "talk.srt",
    });
  });

  it("sends no name when the page has none", async () => {
    const h = harness({ readSuggestedName: () => null });
    await h.controller.start();
    expect(h.save.mock.calls[0][0].suggestedName).toBeNull();
  });
});

describe("one save at a time", () => {
  it("starts no second save while a save runs", async () => {
    let answer = deferred<SubtitleSaveResult>();
    const save = vi.fn(() => answer.promise);
    const h = harness({ save });
    const first = h.controller.start();
    expect(h.store.getState().busy).toBe(true);
    expect(isSubtitleSaveActive(h.store.getState())).toBe(true);
    await h.controller.start();
    await h.controller.start();
    expect(save).toHaveBeenCalledTimes(1);
    answer.resolve({ kind: "canceled" });
    await first;
    expect(h.store.getState().busy).toBe(false);
    // A save can start again after the end.
    answer = deferred<SubtitleSaveResult>();
    const second = h.controller.start();
    expect(save).toHaveBeenCalledTimes(2);
    answer.resolve({ kind: "canceled" });
    await second;
  });
});

describe("the end of a save", () => {
  it("keeps the name of the file and the number of the result, not the result", async () => {
    const h = harness(
      {
        save: () =>
          Promise.resolve({ kind: "saved", path: "/Users/me/Movies/talk.srt" }),
      },
      { result: resultOf(), resultNumber: 7, scope: SCOPE },
    );
    await h.controller.start();
    expect(h.store.getState()).toEqual({
      busy: false,
      failure: null,
      saved: { fileName: "talk.srt", resultNumber: 7 },
    });
    expect(isSubtitleSaveActive(h.store.getState())).toBe(false);
  });

  it("keeps nothing of a save that ends after the result changed", async () => {
    for (const later of [
      // A later recognition stored another result.
      { result: resultOf(), resultNumber: 2 },
      // A removal took the result.
      { result: null, resultNumber: null },
    ]) {
      let resultNow: SubtitleSaveResultNow = { result: resultOf(), resultNumber: 1 };
      const answer = deferred<SubtitleSaveResult>();
      const h = harness({
        readResult: () => resultNow,
        save: () => answer.promise,
      });
      // A save of an earlier result that succeeded is dropped too.
      h.store.setState({ saved: { fileName: "old.srt", resultNumber: 1 } });
      const run = h.controller.start();
      resultNow = later;
      answer.resolve({ kind: "saved", path: "/work/talk.srt" });
      await run;
      expect(h.store.getState()).toEqual({ busy: false, failure: null, saved: null });
    }
  });

  it("shows a failure also when the result changed during the save", async () => {
    let resultNow: SubtitleSaveResultNow = { result: resultOf(), resultNumber: 1 };
    const answer = deferred<SubtitleSaveResult>();
    const h = harness({ readResult: () => resultNow, save: () => answer.promise });
    const run = h.controller.start();
    resultNow = { result: null, resultNumber: null };
    const failure = { code: "writeFailed", detail: "No space left on device" } as const;
    answer.resolve({ kind: "failed", failure });
    await run;
    expect(h.store.getState()).toEqual({ busy: false, failure, saved: null });
  });

  it("shows nothing after a cancel", async () => {
    const h = harness({ save: () => Promise.resolve({ kind: "canceled" }) });
    await h.controller.start();
    expect(h.store.getState()).toEqual({ busy: false, failure: null, saved: null });
  });

  it("opens the error dialog with the failure, and closes it at the dismissal", async () => {
    const failure = { code: "writeFailed", detail: "No space left on device" } as const;
    const h = harness({ save: () => Promise.resolve({ kind: "failed", failure }) });
    await h.controller.start();
    expect(h.store.getState()).toEqual({ busy: false, failure, saved: null });
    expect(isSubtitleSaveErrorOpen(h.store.getState())).toBe(true);
    expect(isSubtitleSaveActive(h.store.getState())).toBe(true);
    h.controller.dismissFailure();
    expect(h.store.getState().failure).toBeNull();
    expect(isSubtitleSaveErrorOpen(h.store.getState())).toBe(false);
    expect(isSubtitleSaveActive(h.store.getState())).toBe(false);
  });

  it("keeps the last save that succeeded after a later cancel or failure", async () => {
    let answer: SubtitleSaveResult = { kind: "saved", path: "/work/one.srt" };
    const h = harness({ save: () => Promise.resolve(answer) });
    await h.controller.start();
    answer = { kind: "canceled" };
    await h.controller.start();
    expect(h.store.getState().saved).toEqual({ fileName: "one.srt", resultNumber: 1 });
    answer = { kind: "failed", failure: { code: "permissionDenied", detail: null } };
    await h.controller.start();
    expect(h.store.getState().saved).toEqual({ fileName: "one.srt", resultNumber: 1 });
  });

  it("ends a save whose call throws as a failure with no detail", async () => {
    const h = harness({ save: () => Promise.reject(new Error("thrown")) });
    await h.controller.start();
    expect(h.store.getState()).toEqual({
      busy: false,
      failure: { code: "unknown", detail: null },
      saved: null,
    });
  });

  it("ends the save and opens the error dialog in one change of the store", async () => {
    const h = harness({
      save: () =>
        Promise.resolve({ kind: "failed", failure: { code: "unknown", detail: null } }),
    });
    const states: SubtitleSaveState[] = [];
    h.store.subscribe((state) => {
      states.push(state);
    });
    await h.controller.start();
    // The start, then the end: never a state with no save and no error dialog in between.
    expect(states.map(isSubtitleSaveActive)).toEqual([true, true]);
    expect(states.map((state) => state.busy)).toEqual([true, false]);
  });
});
