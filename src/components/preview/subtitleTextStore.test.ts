/**
 * The store of the subtitle over the real stores of the playback, the sequence, the timeline, the
 * media and the result (ADR 085).
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createMediaStore } from "@/features/media/store";
import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import type { ImportMediaResult } from "@/features/media/types";
import { createPlaybackStore } from "@/features/playback/store";
import { createSequencePlayback } from "@/features/sequence/playback";
import {
  buildProgramParts,
  type ProgramAction,
} from "@/features/sequence/programParts";
import {
  createRecognitionResultStore,
  installRecognitionResultRemoval,
  type RecognitionResultPiece,
  type SpeechRecognitionResult,
} from "@/features/speech/result";
import { createTimelineStore } from "@/features/timeline/store";
import type { SequenceSource } from "@/features/timeline/sequence";
import type { Clip, Pts, SequenceSegment, TickCount } from "@/types/project";
import { createSubtitleTextStore } from "./subtitleTextStore";

const pts = (value: number) => String(value) as Pts;

/** A 25 fps source of 10 s whose PTS counts frames. Its id is not its path. */
function source(id: string, path: string) {
  const probe = {
    videoTimeBase: { n: 1, d: 25 },
    videoStartPts: pts(0),
    videoEndPts: pts(250),
    videoDurationTicks: "250" as TickCount,
    approximateDurationSeconds: 10,
    avgFrameRate: { n: 25, d: 1 },
    rFrameRate: { n: 25, d: 1 },
    reportedFrameCount: null,
  };
  const revision = { path, size: 1024, mtime: 1_724_976_000 };
  const media = {
    ...revision,
    fileName: path.slice(1),
    probe: {
      ...probe,
      width: 1920,
      height: 1080,
      sampleAspectRatio: null,
      rotation: 0,
      audio: null,
    },
  } as unknown as ImportMediaResult;
  const facts: SequenceSource = { id, ...probe };
  return { id, media, facts, playback: { ...revision, ...probe } };
}

const A = source("A", "/a.mp4");
const B = source("B", "/b.mp4");
const a1: Clip = { id: "a1", sourceId: "A" };
const b1: Clip = { id: "b1", sourceId: "B" };
const a2: Clip = { id: "a2", sourceId: "A" };

function segment(
  id: string,
  inClipId: string,
  inPts: number,
  outClipId: string,
  outPts: number,
): SequenceSegment {
  return { id, inClipId, inPts: pts(inPts), outClipId, outPts: pts(outPts) };
}

function piece(
  segmentId: string,
  clip: Clip,
  inPts: number,
  outPts: number,
  startSeconds: number,
): RecognitionResultPiece {
  return {
    segmentId,
    clipId: clip.id,
    sourceId: clip.sourceId,
    inPts: pts(inPts),
    outPts: pts(outPts),
    videoTimeBase: { n: 1, d: 25 },
    startSeconds,
    endSeconds: startSeconds + (outPts - inPts) / 25,
  };
}

/**
 * The segments s1 (frames 50 to 99 of A) and s2 (frames 75 to 124 of A), and s3 on B. The frames
 * 75 to 99 of A are in two pieces.
 */
const SEGMENTS = [
  segment("s1", "a1", 50, "a1", 100),
  segment("s2", "a1", 75, "a1", 125),
  segment("s3", "b1", 0, "b1", 50),
];
const RESULT: SpeechRecognitionResult = {
  engine: "funAsrNano",
  language: "en",
  audioKey: "key",
  pieces: [
    piece("s1", a1, 50, 100, 0),
    piece("s2", a1, 75, 125, 2),
    piece("s3", b1, 0, 50, 4),
  ],
  cues: [
    { startMs: 0, endMs: 2000, text: "one" },
    { startMs: 2000, endMs: 4000, text: "two" },
    { startMs: 4000, endMs: 5000, text: "three" },
  ],
};

function createElement() {
  let time = 0;
  const element = {
    seeking: false,
    paused: true,
    ended: false,
    readyState: 1,
    duration: 10,
    muted: false,
    playbackRate: 1,
    get currentTime() {
      return time;
    },
    set currentTime(value: number) {
      time = Math.min(value, 10);
      element.seeking = true;
    },
    advanceTo: (value: number) => {
      time = value;
    },
    play: (): Promise<void> => {
      element.paused = false;
      return Promise.resolve();
    },
    pause: () => {
      element.paused = true;
    },
  };
  return element;
}

/** Lets the microtasks of a program play run. */
async function settle(): Promise<void> {
  for (let index = 0; index < 10; index += 1) {
    await Promise.resolve();
  }
}

function harness(
  clips: readonly Clip[] = [a1, b1],
  segments: readonly SequenceSegment[] = SEGMENTS,
) {
  const playback = createPlaybackStore();
  const timeline = createTimelineStore();
  const media = createMediaStore({}, { sources: { A: A.media, B: B.media } });
  timeline.getState().loadSequence(clips, [A.facts, B.facts], segments);
  const results = createRecognitionResultStore();
  installRecognitionResultRemoval(results, timeline);
  const sequence = createSequencePlayback({
    playback,
    timeline,
    media: () => media.getState().sources,
  });
  const isResultCurrent = vi.fn(() => true);
  /** A change of a fact that `isResultCurrent` reads, such as an audio stream or the preset. */
  let changeCurrentFact = (): void => {
    throw new Error("the store did not subscribe");
  };
  const store = createSubtitleTextStore({
    playback,
    sequence: sequence.store,
    timeline,
    media,
    results,
    isResultCurrent,
    subscribeToCurrentFacts: (listener) => {
      changeCurrentFact = listener;
    },
  });
  /** Each text that the store published. */
  const texts: (string | null)[] = [];
  store.subscribe((state) => texts.push(state.text));

  /** Attaches a new element of `which` and shows its first frame, which calibrates it. */
  const show = (which: typeof A) => {
    const element = createElement();
    const key = getSourceRevisionKey(which.media);
    let presented = 0;
    playback.getState().attach(which.playback, element);
    playback.getState().syncReady(key, element);
    playback.getState().syncBrowserDuration(key, element);
    const present = (frame: number): void => {
      presented += 1;
      playback.getState().syncPresentedFrame(key, frame / 25, presented, element);
    };
    present(0);
    return {
      element,
      key,
      /** Presents `frame`, and does not move the element. */
      present,
      /** Ends the seek that runs with no callback of a frame. */
      landed: (): void => {
        element.seeking = false;
        playback.getState().syncSeeked(key, element);
      },
      /** Ends the seek that runs, on `frame`. */
      seeked: (frame: number): void => {
        element.seeking = false;
        playback.getState().syncSeeked(key, element);
        present(frame);
      },
      /** Plays to `frame` and presents it. */
      frame: (frame: number): void => {
        element.advanceTo(frame / 25 + 0.001);
        present(frame);
      },
    };
  };
  const storeResult = (result: SpeechRecognitionResult = RESULT) =>
    results.getState().replace(result, results.getState().removals);
  const text = () => store.getState().text;
  const play = (action: ProgramAction = "program", current: string | null = null) =>
    sequence.startProgramPlay(
      action,
      buildProgramParts(action, timeline.getState(), media.getState().sources, current),
    );
  return {
    playback,
    timeline,
    media,
    results,
    sequence,
    store,
    texts,
    isResultCurrent,
    changeCurrentFact: () => changeCurrentFact(),
    show,
    storeResult,
    text,
    play,
  };
}

describe("the store of the subtitle", () => {
  // The watchdog of a part of a program play is a timer. No test here waits for it.
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("shows the cue of the frame, and nothing with no result", () => {
    const h = harness();
    const a = h.show(A);
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    expect(h.text()).toBeNull();
    // The result comes while the frame is on screen.
    h.storeResult();
    expect(h.text()).toBe("one");
    h.playback.getState().seekToPts(pts(10));
    a.seeked(10);
    expect(h.text()).toBeNull();
  });

  it("publishes once for a cue while the preview plays through it", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(40));
    a.seeked(40);
    h.playback.getState().play();
    for (let frame = 41; frame < 135; frame += 1) {
      a.frame(frame);
    }
    expect(h.playback.getState().isPlaying).toBe(true);
    // The frames 75 to 99 use the first piece, and the frames 100 to 124 only the second one.
    expect(h.texts).toEqual(["one", "two", null]);
  });

  it("publishes nothing during steps inside one cue", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    expect(h.texts).toEqual(["one"]);
    for (let frame = 61; frame < 66; frame += 1) {
      h.playback.getState().seekNominal(1);
      expect(h.playback.getState().presentedFrame).toBeNull();
      expect(h.text()).toBe("one");
      a.seeked(frame);
      expect(h.playback.getState().presentedFrame?.inferredSourcePts).toBe(
        String(frame),
      );
    }
    expect(h.texts).toEqual(["one"]);
  });

  it("keeps the text at the end of a seek with no frame, and changes it with the callback of the frame", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    h.playback.getState().seekToPts(pts(110));
    a.landed();
    // The seek ended, and the store confirms no frame: nothing says that the picture changed.
    expect(h.playback.getState().presentedFrame).toBeNull();
    expect(h.playback.getState().seekTargetSeconds).not.toBeNull();
    expect(h.text()).toBe("one");
    a.present(110);
    expect(h.text()).toBe("two");
    expect(h.texts).toEqual(["one", "two"]);
  });

  it("keeps the text of a paused seek to the frame on screen, which brings no callback", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    // An approximate seek inside frame 60, as a click on the timeline sends it.
    h.playback.getState().seekApproximate(60.6 / 25);
    expect(h.playback.getState().presentedFrame).toBeNull();
    expect(h.text()).toBe("one");
    a.landed();
    // The end of the seek restored the last confirmed frame.
    expect(h.playback.getState().presentedFrame?.inferredSourcePts).toBe("60");
    expect(h.playback.getState().seekTargetSeconds).toBeNull();
    expect(h.texts).toEqual(["one"]);
  });

  it("drops the text at once when the result goes, also during a seek", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    h.playback.getState().seekToPts(pts(62));
    expect(h.text()).toBe("one");
    // Clear Timeline removes the result.
    h.timeline.getState().clearTimeline();
    expect(h.results.getState().result).toBeNull();
    expect(h.text()).toBeNull();
  });

  it("drops the text at once when another clip attaches", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    expect(h.text()).toBe("one");
    // The element of A is still attached, and the frame is still there.
    h.timeline.getState().setAttachedClip("b1");
    expect(h.playback.getState().presentedFrame).not.toBeNull();
    expect(h.text()).toBeNull();
    h.show(B);
    expect(h.text()).toBe("three");
  });

  it("drops the text at once when the calibration is lost during a seek", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    h.playback.getState().seekToPts(pts(61));
    expect(h.text()).toBe("one");
    h.playback.getState().syncPresentationUnavailable(a.key, a.element);
    expect(h.playback.getState().calibrationStatus).toBe("unavailable");
    expect(h.text()).toBeNull();
  });

  it("drops the text at a decode stall and at a reload of the element", () => {
    for (const change of ["stall", "reload"] as const) {
      const h = harness();
      const a = h.show(A);
      h.storeResult();
      h.playback.getState().seekToPts(pts(60));
      a.seeked(60);
      expect(h.text()).toBe("one");
      if (change === "stall") {
        expect(h.playback.getState().syncDecodeStall(a.key, a.element)).toBe(true);
      } else {
        h.playback.getState().replacePreviewElement(a.key);
      }
      expect(h.text(), change).toBeNull();
      // A seek after it waits for the new element, and shows no old text.
      h.playback.getState().seekToPts(pts(61));
      expect(h.playback.getState().seekTargetSeconds, change).not.toBeNull();
      expect(h.text(), change).toBeNull();
    }
  });

  it("follows the source when the file of the attached clip changes", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    const { sources } = h.media.getState();
    // The media store holds a new revision of the file, and the element still shows the old one.
    h.media.setState({ sources: { ...sources, A: { ...A.media, mtime: 1 } } });
    expect(h.text()).toBeNull();
    h.media.setState({ sources });
    expect(h.text()).toBe("one");
  });

  it("uses the piece that plays in a program play, and the first piece after it", async () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    // The frames 75 to 99 are in the pieces of s1 and s2. The play starts at s2.
    h.play("program", "s2");
    a.seeked(75);
    a.frame(80);
    expect(h.sequence.store.getState().programRun?.piece.position).toBe(1);
    expect(h.text()).toBe("two");
    h.sequence.endProgramPlay();
    await settle();
    expect(h.text()).toBe("one");
  });

  it("goes from part to part on one element with no flash", async () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.play();
    a.seeked(50);
    a.frame(99);
    await settle();
    // The seek to the start of the second part runs, and the picture of the first part stays.
    expect(h.sequence.store.getState().programRun?.piece.position).toBe(1);
    expect(h.playback.getState().presentedFrame).toBeNull();
    expect(h.text()).toBe("one");
    a.seeked(75);
    expect(h.text()).toBe("two");
    expect(h.texts).toEqual(["one", "two"]);
  });

  it("shows no text while the clip of the next part loads", async () => {
    const h = harness([a1, b1], [SEGMENTS[0], SEGMENTS[2]]);
    const a = h.show(A);
    h.storeResult({ ...RESULT, pieces: [RESULT.pieces[0], RESULT.pieces[2]] });
    h.play();
    a.seeked(50);
    a.frame(99);
    await settle();
    expect(h.timeline.getState().attachedClipId).toBe("b1");
    expect(h.playback.getState().attachedSourceRevisionKey).toBe(a.key);
    expect(h.text()).toBeNull();
  });

  it("asks whether the result is current only while a program play runs", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    expect(h.isResultCurrent).not.toHaveBeenCalled();
    h.isResultCurrent.mockReturnValue(false);
    h.play("program", "s2");
    a.seeked(80);
    expect(h.isResultCurrent).toHaveBeenLastCalledWith(RESULT);
    // The result has the piece with the same ids and range.
    expect(h.text()).toBe("two");
  });

  it("finds the text again with no new frame when the result stops being current in a program play", () => {
    // The user recognized s2, deleted it and marked the same range again, as the segment `new`.
    const h = harness(
      [a1, b1],
      [SEGMENTS[0], segment("new", "a1", 75, "a1", 125), SEGMENTS[2]],
    );
    const a = h.show(A);
    h.storeResult();
    h.play("program", "new");
    a.seeked(80);
    expect(h.text()).toBe("two");
    const { presentedFrame } = h.playback.getState();
    h.isResultCurrent.mockReturnValue(false);
    expect(h.text()).toBe("two");
    h.changeCurrentFact();
    // The result has no piece with the ids of the new segment.
    expect(h.text()).toBeNull();
    h.isResultCurrent.mockReturnValue(true);
    h.changeCurrentFact();
    expect(h.text()).toBe("two");
    expect(h.playback.getState().presentedFrame).toBe(presentedFrame);
  });

  it("does nothing at a change of such a fact with no program play", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    const readPlayback = vi.spyOn(h.playback, "getState");
    const readResult = vi.spyOn(h.results, "getState");
    h.changeCurrentFact();
    expect(readPlayback).not.toHaveBeenCalled();
    expect(readResult).not.toHaveBeenCalled();
    expect(h.isResultCurrent).not.toHaveBeenCalled();
    expect(h.text()).toBe("one");
  });

  it("finds the source of a clip that uses the source of another clip", () => {
    const h = harness([a1, b1, a2], SEGMENTS);
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    h.timeline.getState().setAttachedClip("a2");
    // The same element shows the same frame of the same source.
    expect(h.text()).toBe("one");
  });
});
