/** Which subtitle shows after each change of the playback (ADR 085). */

import { describe, expect, it } from "vitest";
import type { SpeechRecognitionResult } from "@/features/speech/result";
import type { Pts } from "@/types/project";
import {
  NO_SUBTITLE,
  stepSubtitleText,
  type SubtitlePlayback,
  type SubtitleStepInput,
  type SubtitleTextState,
} from "./subtitleTextStep";

const pts = (value: number) => String(value) as Pts;

/** One piece of source A at 25 fps. One cue holds the frames 10 to 19, and one 30 to 39. */
const RESULT: SpeechRecognitionResult = {
  engine: "funAsrNano",
  language: "en",
  audioKey: "key",
  pieces: [
    {
      segmentId: "s1",
      clipId: "a1",
      sourceId: "A",
      inPts: pts(0),
      outPts: pts(100),
      videoTimeBase: { n: 1, d: 25 },
      startSeconds: 0,
      endSeconds: 4,
    },
  ],
  cues: [
    { startMs: 400, endMs: 800, text: "one" },
    { startMs: 1200, endMs: 1600, text: "two" },
  ],
};

const PLAYBACK: SubtitlePlayback = {
  presentedFrame: null,
  calibrationStatus: "ready",
  isAttached: true,
  isReady: true,
  decodeStall: null,
  isRecalibrating: false,
  seekTargetSeconds: null,
  attachedSourceRevisionKey: "/a.mp4",
  reloadGeneration: 0,
};

/** The playback facts with frame `index` on screen. */
const onFrame = (
  index: number,
  more: Partial<SubtitlePlayback> = {},
): SubtitlePlayback => ({
  ...PLAYBACK,
  presentedFrame: { mediaTime: index / 25, inferredSourcePts: pts(index) },
  ...more,
});

/** The playback facts of a seek whose frame did not come yet. */
const seeking = (more: Partial<SubtitlePlayback> = {}): SubtitlePlayback => ({
  ...PLAYBACK,
  seekTargetSeconds: 0.44,
  ...more,
});

function step(
  previous: SubtitleTextState,
  playback: SubtitlePlayback,
  more: Partial<Omit<SubtitleStepInput, "playback">> = {},
): SubtitleTextState {
  return stepSubtitleText(previous, {
    playback,
    sourceId: "A",
    result: RESULT,
    programPiece: null,
    isCurrent: false,
    ...more,
  });
}

/** The state with frame 10 on screen, the first frame of "one". */
const ONE = step(NO_SUBTITLE, onFrame(10));

describe("the subtitle of the frame on screen", () => {
  it("is the text of the frame", () => {
    expect(ONE.text).toBe("one");
    expect(step(ONE, onFrame(19)).text).toBe("one");
    expect(step(ONE, onFrame(20)).text).toBeNull();
    expect(step(ONE, onFrame(30)).text).toBe("two");
  });

  it("is the text of a frame that comes while the target of a seek is still set", () => {
    // A scrub that goes on presents a frame, and the next seek waits.
    expect(step(ONE, onFrame(30, { seekTargetSeconds: 0.44 })).text).toBe("two");
    expect(step(ONE, onFrame(25, { seekTargetSeconds: 0.44 })).text).toBeNull();
  });

  it("uses the piece of the program play", () => {
    const programPiece = {
      segmentId: "s1",
      clipId: "a1",
      sourceId: "A",
      inPts: pts(0),
      outPts: pts(100),
      position: 1,
    };
    // The result has no piece at position 1, and it has the piece with these ids.
    expect(
      step(NO_SUBTITLE, onFrame(10), { programPiece, isCurrent: true }).text,
    ).toBeNull();
    expect(
      step(NO_SUBTITLE, onFrame(10), { programPiece, isCurrent: false }).text,
    ).toBe("one");
  });
});

describe("the subtitle during a seek", () => {
  it("stays during a step inside a cue, so it does not flash", () => {
    const during = step(ONE, seeking());
    expect(during.text).toBe("one");
    expect(step(during, onFrame(11)).text).toBe("one");
  });

  it("stays during several seeks with no frame between them, as with a held step key", () => {
    let state = ONE;
    for (let index = 0; index < 5; index += 1) {
      state = step(state, seeking({ seekTargetSeconds: 0.44 + index / 25 }));
      expect(state.text).toBe("one");
    }
  });

  it("goes at the frame of a step out of the cue, and not before", () => {
    const during = step(step(ONE, onFrame(19)), seeking({ seekTargetSeconds: 0.8 }));
    expect(during.text).toBe("one");
    expect(step(during, onFrame(20)).text).toBeNull();
  });

  it("changes at the frame of a seek to another cue", () => {
    const during = step(ONE, seeking({ seekTargetSeconds: 1.2 }));
    expect(during.text).toBe("one");
    expect(step(during, onFrame(30)).text).toBe("two");
  });

  it("does not come during a seek from a frame with no subtitle", () => {
    const none = step(ONE, onFrame(25));
    expect(step(none, seeking()).text).toBeNull();
    expect(step(NO_SUBTITLE, seeking()).text).toBeNull();
  });

  it("goes when the seek fails: no frame and no target", () => {
    const during = step(ONE, seeking());
    expect(step(during, PLAYBACK).text).toBeNull();
  });

  it("stays when only the piece of the program play, or whether the result is current, changes", () => {
    const programPiece = {
      segmentId: "s2",
      clipId: "a1",
      sourceId: "A",
      inPts: pts(50),
      outPts: pts(90),
      position: 1,
    };
    expect(step(ONE, seeking(), { programPiece, isCurrent: true }).text).toBe("one");
  });
});

type Change = readonly [
  name: string,
  playback: Partial<SubtitlePlayback>,
  more: Partial<Omit<SubtitleStepInput, "playback">>,
];

describe("the end of the subtitle", () => {
  // Each change ends the subtitle also while a seek is pending, and a later seek that has no
  // frame does not bring it back.
  const ends: readonly Change[] = [
    ["the element goes", { isAttached: false }, {}],
    ["the element is not ready", { isReady: false }, {}],
    ["the calibration is lost", { calibrationStatus: "unavailable" }, {}],
    ["the calibration starts again", { calibrationStatus: "calibrating" }, {}],
    ["a decode stall", { decodeStall: { atSeconds: 1 } }, {}],
    ["a recalibration", { isRecalibrating: true }, {}],
    ["no source", {}, { sourceId: null }],
    ["the result goes", {}, { result: null }],
  ];

  it.each(ends)("%s, with a frame and with no frame", (_name, playback, more) => {
    expect(step(ONE, onFrame(11, playback), more).text).toBeNull();
    const after = step(ONE, seeking(playback), more);
    // The state holds nothing of the text before, so it does not keep a removed result.
    expect(after).toBe(NO_SUBTITLE);
    expect(step(after, seeking()).text).toBeNull();
  });

  const replacements: readonly Change[] = [
    ["another file", { attachedSourceRevisionKey: "/b.mp4" }, {}],
    ["a new element for the same file", { reloadGeneration: 1 }, {}],
    ["another source of the same file", {}, { sourceId: "B" }],
    ["another result", {}, { result: { ...RESULT } }],
  ];

  it.each(replacements)(
    "%s, while a seek with no frame is pending",
    (_name, playback, more) => {
      expect(step(ONE, seeking(playback), more).text).toBeNull();
    },
  );

  it("finds the text of the frame again with a new result", () => {
    const next = {
      ...RESULT,
      cues: [{ startMs: 0, endMs: 4000, text: "new" }],
    };
    expect(step(ONE, onFrame(10), { result: next }).text).toBe("new");
  });
});
