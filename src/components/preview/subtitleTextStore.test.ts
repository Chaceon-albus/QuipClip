/**
 * The store of the subtitle and of the current cue over the real stores of the playback, the
 * timeline, the media, the audio stream overrides and the results (ADR 091).
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createAudioOverrideStore } from "@/features/media/audioOverrideStore";
import type { AudioStreamOverride } from "@/features/media/audioStream";
import { createMediaStore } from "@/features/media/store";
import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import type { ImportMediaResult } from "@/features/media/types";
import { createPlaybackStore } from "@/features/playback/store";
import { createSequencePlayback } from "@/features/sequence/playback";
import { buildProgramParts } from "@/features/sequence/programParts";
import {
  createRecognitionResultStore,
  installRecognitionResultRemoval,
  recognizedAudioKey,
  type SpeechRecognitionResult,
} from "@/features/speech/result";
import { createTimelineStore } from "@/features/timeline/store";
import type { SequenceSource } from "@/features/timeline/sequence";
import type { Clip, Pts, SequenceSegment, TickCount } from "@/types/project";
import type { SubtitleTextState } from "./subtitleTextStep";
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
      formatNames: ["mov"],
      audio: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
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

/** The second audio stream of a source. */
const SECOND_STREAM: AudioStreamOverride = {
  index: 2,
  codec: "opus",
  sampleRate: 48000,
  channels: 1,
};

function resultOf(
  { media }: typeof A,
  cues: SpeechRecognitionResult["cues"],
  override?: AudioStreamOverride,
): SpeechRecognitionResult {
  return {
    engine: "funAsrNano",
    language: "en",
    audioKey: recognizedAudioKey(media, override),
    videoStartPts: pts(0),
    videoTimeBase: { n: 1, d: 25 },
    cues,
  };
}

/** The frames 50 to 99 of A have the subtitle "one", and the frames 100 to 124 have "two". */
const RESULT_A = resultOf(A, [
  { startMs: 2000, endMs: 4000, text: "one" },
  { startMs: 4000, endMs: 5000, text: "two" },
]);
/** The frames 0 to 24 of B have the subtitle "three". */
const RESULT_B = resultOf(B, [{ startMs: 0, endMs: 1000, text: "three" }]);

/** The segments s1 (frames 50 to 99 of A) and s2 (frames 75 to 124 of A), and s3 on B. */
const SEGMENTS = [
  segment("s1", "a1", 50, "a1", 100),
  segment("s2", "a1", 75, "a1", 125),
  segment("s3", "b1", 0, "b1", 50),
];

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

/** The clip and the number of the current cue, or null. */
function currentOf({ current }: SubtitleTextState): string | null {
  return current === null ? null : `${current.clipId} ${current.cue}`;
}

function harness(
  clips: readonly Clip[] = [a1, b1],
  segments: readonly SequenceSegment[] = SEGMENTS,
) {
  const playback = createPlaybackStore();
  const timeline = createTimelineStore();
  const media = createMediaStore({}, { sources: { A: A.media, B: B.media } });
  timeline.getState().loadSequence(clips, [A.facts, B.facts], segments);
  const audioOverrides = createAudioOverrideStore();
  const results = createRecognitionResultStore();
  installRecognitionResultRemoval(results, timeline);
  const sequence = createSequencePlayback({
    playback,
    timeline,
    media: () => media.getState().sources,
  });
  const store = createSubtitleTextStore({
    playback,
    timeline,
    media,
    audioOverrides,
    results,
  });
  /** Each change of the text, as the overlay sees it. */
  const texts: (string | null)[] = [];
  /** Each change of the current cue, as the subtitle window sees it: its clip and its number. */
  const currents: (string | null)[] = [];
  store.subscribe((state, previous) => {
    if (state.text !== previous.text) {
      texts.push(state.text);
    }
    if (state.current !== previous.current) {
      currents.push(currentOf(state));
    }
  });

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
  /** Stores the results of A and of B, or the results given. */
  const storeResult = (...given: SpeechRecognitionResult[]) => {
    for (const result of given.length === 0 ? [RESULT_A, RESULT_B] : given) {
      results.getState().keep(result, results.getState().removals);
    }
  };
  const text = () => store.getState().text;
  const current = () => currentOf(store.getState());
  const play = () =>
    sequence.startProgramPlay(
      "program",
      buildProgramParts("program", timeline.getState(), media.getState().sources, null),
    );
  return {
    playback,
    timeline,
    media,
    audioOverrides,
    results,
    sequence,
    store,
    texts,
    currents,
    show,
    storeResult,
    text,
    current,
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
    // Clear Timeline removes the results.
    h.timeline.getState().clearTimeline();
    expect(h.results.getState().results.size).toBe(0);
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

  it("does not depend on the marked segments or on a program play", async () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    // Frame 80 is in the segments s1 and s2.
    h.play();
    a.seeked(50);
    a.frame(80);
    expect(h.text()).toBe("one");
    h.sequence.endProgramPlay();
    await settle();
    expect(h.text()).toBe("one");
    h.timeline.getState().selectAllSegments();
    h.timeline.getState().deleteSelectedSegments();
    expect(h.timeline.getState().sequenceSegments).toEqual([]);
    expect(h.text()).toBe("one");
    expect(h.texts).toEqual(["one"]);
  });

  it("follows the audio track of the source, and shows the first subtitle again after a change back", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    expect(h.text()).toBe("one");
    h.audioOverrides.getState().replaceOverrides({ A: SECOND_STREAM });
    expect(h.text()).toBeNull();
    // The new track gets a result of its own.
    h.storeResult(
      resultOf(A, [{ startMs: 0, endMs: 9000, text: "second" }], SECOND_STREAM),
    );
    expect(h.text()).toBe("second");
    h.audioOverrides.getState().replaceOverrides({});
    expect(h.text()).toBe("one");
  });

  it("shows the subtitle of a new result of the same video at once", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    h.storeResult(resultOf(A, [{ startMs: 0, endMs: 9000, text: "new" }]));
    expect(h.text()).toBe("new");
    h.storeResult(resultOf(A, []));
    expect(h.text()).toBeNull();
  });

  it("finds the result again after the removal of the clip and its Undo", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    expect(h.text()).toBe("one");
    h.timeline.getState().removeClip(0);
    // The element still shows the video of the removed clip.
    expect(h.text()).toBeNull();
    h.timeline.getState().undo();
    h.timeline.getState().setAttachedClip("a1");
    expect(h.text()).toBe("one");
  });

  it("makes no key and no lookup for a frame", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(50));
    a.seeked(50);
    // A lookup reads these two stores, and no other part of the harness reads them.
    const reads = [
      vi.spyOn(h.results, "getState"),
      vi.spyOn(h.audioOverrides, "getState"),
    ];
    h.playback.getState().play();
    for (let frame = 51; frame < 110; frame += 1) {
      a.frame(frame);
    }
    expect(h.text()).toBe("two");
    for (const read of reads) {
      expect(read).not.toHaveBeenCalled();
    }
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
    expect(h.sequence.store.getState().programRun?.part).toBe(2);
    expect(h.playback.getState().presentedFrame).toBeNull();
    expect(h.text()).toBe("one");
    // Frame 75 is a frame of the same subtitle.
    a.seeked(75);
    expect(h.text()).toBe("one");
    a.frame(110);
    expect(h.text()).toBe("two");
    expect(h.texts).toEqual(["one", "two"]);
  });

  it("shows no text while the clip of the next part loads", async () => {
    const h = harness([a1, b1], [SEGMENTS[0], SEGMENTS[2]]);
    const a = h.show(A);
    h.storeResult();
    h.play();
    a.seeked(50);
    a.frame(99);
    await settle();
    expect(h.timeline.getState().attachedClipId).toBe("b1");
    expect(h.playback.getState().attachedSourceRevisionKey).toBe(a.key);
    expect(h.text()).toBeNull();
  });

  it("shows one result on two clips of one source", () => {
    const h = harness([a1, b1, a2], SEGMENTS);
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    h.timeline.getState().setAttachedClip("a2");
    // The same element shows the same frame of the same source.
    expect(h.text()).toBe("one");
  });

  it("changes the current cue only at the start of a cue, also through a pause", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult(
      resultOf(A, [
        { startMs: 2000, endMs: 2400, text: "one" },
        { startMs: 4000, endMs: 5000, text: "two" },
      ]),
    );
    h.playback.getState().seekToPts(pts(40));
    a.seeked(40);
    expect(h.current()).toBeNull();
    const publish = vi.fn();
    h.store.subscribe(publish);
    h.playback.getState().play();
    for (let frame = 41; frame < 150; frame += 1) {
      a.frame(frame);
    }
    expect(h.texts).toEqual(["one", null, "two", null]);
    expect(h.currents).toEqual(["a1 0", "a1 1"]);
    // The start and the end of each cue, and no other frame.
    expect(publish).toHaveBeenCalledTimes(4);
  });

  it("keeps the cue on its clip during a seek to another clip of the same source", async () => {
    const h = harness([a1, b1, a2], SEGMENTS);
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    expect(h.current()).toBe("a1 0");
    h.sequence.seekToClipTime("a2", { seconds: 4.4, frameIndex: 110 });
    expect(h.timeline.getState().attachedClipId).toBe("a2");
    expect(h.playback.getState().presentedFrame).toBeNull();
    await settle();
    expect(h.current()).toBe("a1 0");
    a.seeked(110);
    expect(h.current()).toBe("a2 1");
    expect(h.currents).toEqual(["a1 0", "a2 1"]);
  });

  it("keeps the cue on its clip when the seek first ends a segment playback", async () => {
    const h = harness([a1, b1, a2], SEGMENTS);
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().playSegment(pts(50), pts(100));
    a.seeked(60);
    expect(h.playback.getState().playbackStop).not.toBeNull();
    expect(h.current()).toBe("a1 0");
    // The playback store writes the end of the stop point before the seek, with the old frame.
    h.sequence.seekToClipTime("a2", { seconds: 4.4, frameIndex: 110 });
    await settle();
    a.seeked(110);
    expect(h.currents).toEqual(["a1 0", "a2 1"]);
  });

  it("keeps the cue on its clip when a playback goes on into the next clip of the same source", async () => {
    const h = harness([a1, a2], []);
    const a = h.show(A);
    h.storeResult(
      resultOf(A, [
        { startMs: 0, endMs: 1000, text: "first" },
        { startMs: 9000, endMs: 10_000, text: "last" },
      ]),
    );
    h.playback.getState().seekToPts(pts(240));
    a.seeked(240);
    h.playback.getState().play();
    h.playback.getState().syncPlay(a.key, a.element);
    a.frame(249);
    expect(h.current()).toBe("a1 1");
    // The element pauses at its end before it sends `ended`.
    a.element.paused = true;
    h.sequence.notePause(true);
    h.playback.getState().syncPause(a.key, a.element);
    expect(h.sequence.handleEnded()).toBe(true);
    expect(h.timeline.getState().attachedClipId).toBe("a2");
    await settle();
    expect(h.current()).toBe("a1 1");
    expect(h.text()).toBe("last");
    a.seeked(0);
    expect(h.current()).toBe("a2 0");
    expect(a.element.paused).toBe(false);
    a.frame(1);
    a.frame(30);
    // The changes before the end of a1 are the first frame and the seek to the frame 240.
    expect(h.currents).toEqual(["a1 0", "a1 1", "a2 0"]);
    expect(h.texts).toEqual(["first", "last", "first", null]);
  });

  it("moves the cue to the other clip when the frame on screen needs no seek", async () => {
    const h = harness([a1, b1, a2], SEGMENTS);
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    h.timeline.getState().setAttachedClip("a2");
    await settle();
    expect(h.playback.getState().presentedFrame).not.toBeNull();
    expect(h.currents).toEqual(["a1 0", "a2 0"]);
    expect(h.texts).toEqual(["one"]);
  });

  it("has no current cue at once when a clip of another source attaches", () => {
    const h = harness();
    const a = h.show(A);
    h.storeResult();
    h.playback.getState().seekToPts(pts(60));
    a.seeked(60);
    h.timeline.getState().setAttachedClip("b1");
    expect(h.current()).toBeNull();
  });
});
