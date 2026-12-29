/** The request for attention at the end of a speech recognition (ADR 110). */

import { describe, expect, it, vi } from "vitest";
import {
  createRecognizeSpeechDialogStore,
  type RecognizeSpeechOutcome,
  type RecognizeSpeechPhase,
  type RecognizeSpeechRest,
} from "@/components/speech/recognizeSpeechDialogController";
import {
  endsRecognitionForAttention,
  startRecognitionAttentionSync,
} from "./recognitionAttentionSync";

const IDLE: RecognizeSpeechRest = { kind: "idle" };

const FACTS = {
  job: 1,
  engine: "funAsrNano",
  language: "en",
  duration: "00:00:10",
} as const;

function running(
  before: RecognizeSpeechRest = IDLE,
): Extract<RecognizeSpeechPhase, { kind: "running" }> {
  return {
    ...FACTS,
    kind: "running",
    before,
    audioKey: "a",
    replacesChanges: false,
    preparing: null,
    progress: null,
  };
}

/** The phase after the page stopped a recognition, because its result has no place any more. */
const CANCELING: RecognizeSpeechPhase = {
  ...FACTS,
  kind: "canceling",
  before: IDLE,
  cause: "removal",
};

function ended(outcome: RecognizeSpeechOutcome): RecognizeSpeechRest {
  return { kind: "ended", outcome };
}

const FINISHED = ended({
  kind: "finished",
  cueCount: 2,
  audioKey: "a",
  engine: "funAsrNano",
  language: "en",
  duration: "00:00:10",
});
const FAILED = ended({
  kind: "failed",
  code: "workerFailed",
  detail: null,
  engine: "funAsrNano",
  language: "en",
});
const DISCARDED = ended({ kind: "discarded", cause: "removal" });

function flushPromises(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

describe("endsRecognitionForAttention", () => {
  it.each([
    ["finished", FINISHED],
    ["failed", FAILED],
  ])("is true when a recognition that runs ends as %s", (_name, next) => {
    expect(endsRecognitionForAttention(running(), next)).toBe(true);
  });

  it("is false for a recognition that the user or the page stopped", () => {
    expect(endsRecognitionForAttention(running(), CANCELING)).toBe(false);
    for (const next of [IDLE, DISCARDED, FAILED, FINISHED]) {
      expect(endsRecognitionForAttention(CANCELING, next)).toBe(false);
    }
    expect(endsRecognitionForAttention(running(), DISCARDED)).toBe(false);
  });

  it("is false for an older outcome that comes back", () => {
    expect(endsRecognitionForAttention(running(FAILED), FAILED)).toBe(false);
    expect(endsRecognitionForAttention(running(FAILED), IDLE)).toBe(false);
  });

  it("is false for a change with no recognition before it", () => {
    for (const next of [IDLE, FINISHED, running()]) {
      expect(endsRecognitionForAttention(IDLE, next)).toBe(false);
      expect(endsRecognitionForAttention(FAILED, next)).toBe(false);
    }
  });
});

describe("startRecognitionAttentionSync", () => {
  function setup(isFocused: () => Promise<boolean> = () => Promise.resolve(false)) {
    const store = createRecognizeSpeechDialogStore();
    const focus = vi.fn(isFocused);
    const requestAttention = vi.fn(() => Promise.resolve());
    const stop = startRecognitionAttentionSync({
      store,
      isFocused: focus,
      requestAttention,
      enabled: true,
    });
    const go = (phase: RecognizeSpeechPhase) => {
      store.setState({ phase });
    };
    return { store, focus, requestAttention, stop, go };
  }

  it.each([
    ["finishes", FINISHED],
    ["fails", FAILED],
  ])("requests attention once when a recognition %s", async (_name, end) => {
    const { store, focus, requestAttention, go } = setup();
    store.setState({ phase: running(), jobs: 1 });
    go(end);
    // The user opens the dialog on the outcome. The phase stays.
    store.setState({ open: true });
    await flushPromises();
    expect(focus).toHaveBeenCalledTimes(1);
    expect(requestAttention).toHaveBeenCalledTimes(1);
  });

  it("requests attention for each recognition", async () => {
    const { store, requestAttention, go } = setup();
    for (const [index, end] of [FINISHED, FAILED].entries()) {
      // As a start does: the store counts the recognition, and the phase has its number.
      const job = index + 1;
      store.setState({ phase: { ...running(), job }, jobs: job });
      go(end);
      await flushPromises();
    }
    expect(requestAttention).toHaveBeenCalledTimes(2);
  });

  it("requests nothing while the window has the focus", async () => {
    const { requestAttention, go } = setup(() => Promise.resolve(true));
    go(running());
    go(FINISHED);
    await flushPromises();
    expect(requestAttention).not.toHaveBeenCalled();
  });

  it("does not read the focus for a stop, or for the progress", async () => {
    const { focus, go } = setup();
    go(running());
    go({ ...running(), progress: { doneSeconds: 1, totalSeconds: 10 } });
    go(CANCELING);
    go(DISCARDED);
    await flushPromises();
    expect(focus).not.toHaveBeenCalled();
  });

  it("drops the answer of the focus when the outcome is gone", async () => {
    let answer: (focused: boolean) => void = () => {};
    const { requestAttention, go } = setup(
      () =>
        new Promise((resolve) => {
          answer = resolve;
        }),
    );
    go(running());
    go(FINISHED);
    go(IDLE);
    answer(false);
    await flushPromises();
    expect(requestAttention).not.toHaveBeenCalled();
  });

  it("drops the answer when a newer recognition ran and its cancel brought the outcome back", async () => {
    let answer: (focused: boolean) => void = () => {};
    const { store, requestAttention, go } = setup(
      () =>
        new Promise((resolve) => {
          answer = resolve;
        }),
    );
    store.setState({ phase: running(), jobs: 1 });
    go(FAILED);
    store.setState({ phase: { ...running(FAILED), job: 2 }, jobs: 2 });
    go({ ...FACTS, job: 2, kind: "canceling", before: FAILED, cause: "user" });
    go(FAILED);
    answer(false);
    await flushPromises();
    expect(requestAttention).not.toHaveBeenCalled();
  });

  it("requests nothing after the stop of the sync", async () => {
    const { focus, requestAttention, stop, go } = setup();
    go(running());
    go(FINISHED);
    stop();
    await flushPromises();
    go(running());
    go(FAILED);
    await flushPromises();
    expect(focus).toHaveBeenCalledTimes(1);
    expect(requestAttention).not.toHaveBeenCalled();
  });

  it("ignores a focus query that fails", async () => {
    const { requestAttention, go } = setup(() =>
      Promise.reject(new Error("no window")),
    );
    go(running());
    go(FINISHED);
    await flushPromises();
    expect(requestAttention).not.toHaveBeenCalled();
  });

  it("does nothing when it is not enabled", () => {
    const store = createRecognizeSpeechDialogStore();
    const isFocused = vi.fn(() => Promise.resolve(false));
    startRecognitionAttentionSync({ store, isFocused, enabled: false });
    store.setState({ phase: running() });
    store.setState({ phase: FINISHED });
    expect(isFocused).not.toHaveBeenCalled();
  });
});
