/**
 * The request of a recognition that the main window would make now, the pieces that the result
 * records, the duration of its audio, and the test of a current result (ADR 085, "The result").
 * ADR 085 plans Save Subtitles and the subtitle on the preview as the readers of
 * `isRecognitionResultCurrent`. Neither exists yet.
 */

import { describe, expect, it } from "vitest";
import type { MediaProbe } from "@/features/media/types";
import { resolveTimecodeDisplay } from "@/features/playback";
import {
  buildRecognitionResult,
  isRecognitionResultCurrent,
  recognitionAudioKey,
  recognitionRequestPieces,
  type SpeechRecognitionResult,
} from "@/features/speech/result";
import { formatSegmentTotal, totalExportSegments } from "@/features/timeline";
import { createTimelineStore } from "@/features/timeline/store";
import { MILLISECONDS_TIMECODE_DISPLAY } from "@/lib/timecode";
import {
  formatRecognitionDuration,
  recognitionPresetOf,
  recognitionPresetStateOf,
  recognitionRequestOf,
  type RecognitionStoreFacts,
} from "./recognitionRequestNow";
import {
  pts,
  SECOND_STREAM,
  testFacts,
  testImported,
  testPreset,
  testSegment,
  testSettings,
  testSource,
  TWO_SEGMENTS,
  twoClipTimeline,
} from "./speechTestSupport";

/** The result of a recognition of the request of `facts`, with no cue. */
function resultOf(facts: RecognitionStoreFacts): SpeechRecognitionResult {
  const { scope, pieces } = recognitionRequestOf(facts);
  if (scope === null || pieces === null) {
    throw new Error("the test request did not build");
  }
  const result = buildRecognitionResult(
    {
      engine: "funAsrNano",
      language: "en",
      audioKey: recognitionAudioKey(scope),
      pieces,
    },
    { cues: [], starts: pieces.map((_, index) => index), lengthSeconds: pieces.length },
  );
  if (result === null) {
    throw new Error("the test result did not build");
  }
  return result;
}

describe("the preset of a recognition", () => {
  it("is the preset that the setup step uses with no choice: the active preset, else the first", () => {
    const first = testPreset({ id: "first", name: "First" });
    const second = testPreset({ id: "second", name: "Second" });
    expect(
      recognitionPresetOf({
        ...testSettings([first, second]),
        activePresetId: "second",
      }),
    ).toBe(second);
    expect(
      recognitionPresetOf({ ...testSettings([first, second]), activePresetId: "gone" }),
    ).toBe(first);
    expect(recognitionPresetOf(testSettings([]))).toBeNull();
    expect(recognitionPresetOf(null)).toBeNull();
  });

  it("does not test the pair of the container and the audio encoder: a recognition writes no file", () => {
    // The setup step blocks an export with video and audio of this pair (ADR 023).
    const movFlac = testPreset({ container: "mov", audioEncoder: "flac" });
    expect(recognitionPresetOf(testSettings([movFlac]))).toBe(movFlac);
    expect(
      recognitionRequestOf(
        testFacts(twoClipTimeline(), { settings: testSettings([movFlac]) }),
      ).scope,
    ).not.toBeNull();
  });
});

describe("the state of the preset of a recognition", () => {
  const preset = testPreset();

  it("is ready with a preset, also after a later failed write of the settings", () => {
    expect(recognitionPresetStateOf(testSettings(), "ready", preset)).toBe("ready");
    expect(recognitionPresetStateOf(testSettings(), "error", preset)).toBe("ready");
  });

  it("is none when the settings document gives no preset", () => {
    for (const status of ["ready", "error", "saving"] as const) {
      expect(recognitionPresetStateOf(testSettings([]), status, null)).toBe("none");
    }
  });

  it("is loading with no settings document until a read fails, and failed after it", () => {
    for (const status of ["idle", "loading"] as const) {
      expect(recognitionPresetStateOf(null, status, null)).toBe("loading");
    }
    expect(recognitionPresetStateOf(null, "error", null)).toBe("failed");
  });

  it("is the state of the request that the main window would make now", () => {
    const timeline = twoClipTimeline();
    expect(recognitionRequestOf(testFacts(timeline)).presetState).toBe("ready");
    expect(
      recognitionRequestOf(
        testFacts(timeline, { settings: testSettings([]), settingsStatus: "ready" }),
      ).presetState,
    ).toBe("none");
    expect(
      recognitionRequestOf(
        testFacts(timeline, { settings: null, settingsStatus: "loading" }),
      ),
    ).toMatchObject({ presetState: "loading", preset: null, scope: null });
    expect(
      recognitionRequestOf(
        testFacts(timeline, { settings: null, settingsStatus: "error" }),
      ).presetState,
    ).toBe("failed");
  });
});

describe("the shown duration of a recognition: the total of the marked segments", () => {
  const timeline = twoClipTimeline().getState();
  const virtual = timeline.virtual;
  if (virtual === null) {
    throw new Error("the test sequence has no virtual axis");
  }
  // The probe of the sequence: the virtual time base and origin, with no frame rate.
  const probe = {
    videoTimeBase: virtual.timeBase,
    videoStartPts: virtual.originPts,
  } as unknown as MediaProbe;

  it("is the total of the segments of the export, as the Export tooltip writes it", () => {
    for (const format of ["milliseconds", "frames"] as const) {
      const display = resolveTimecodeDisplay(format, probe);
      expect(formatRecognitionDuration(timeline, probe, format)).toBe(
        formatSegmentTotal(totalExportSegments(timeline, probe, display), display),
      );
    }
    // 1 s of `x`, and 2 s and 1/30 s of `y`.
    expect(formatRecognitionDuration(timeline, probe, "milliseconds")).toBe(
      "00:00:03.033",
    );
  });

  it("is in milliseconds with no probe of the sequence, from the sources of the segments", () => {
    for (const absent of [null, undefined]) {
      expect(formatRecognitionDuration(timeline, absent, "frames")).toBe(
        formatSegmentTotal(
          totalExportSegments(timeline, null, MILLISECONDS_TIMECODE_DISPLAY),
          MILLISECONDS_TIMECODE_DISPLAY,
        ),
      );
      expect(formatRecognitionDuration(timeline, absent, "frames")).toBe(
        "00:00:03.033",
      );
    }
  });
});

describe("the request that the main window would make now", () => {
  it("counts the segments of the export, and has a scope and the pieces of each segment in the order of the export", () => {
    const request = recognitionRequestOf(testFacts(twoClipTimeline()));
    expect(request.segmentCount).toBe(2);
    expect(request.preset?.id).toBe("default");
    expect(request.scope?.streams).toBe("videoAndAudio");
    expect(
      request.scope?.pieces.map((piece) => [piece.sourceId, piece.inPts, piece.outPts]),
    ).toEqual([
      ["A", "1000", "2000"],
      ["A", "8000", "10000"],
      ["B", "0", "3000"],
    ]);
    // A segment that crosses the end of a clip gives one piece on each clip.
    expect(request.pieces).toEqual([
      {
        segmentId: "x",
        clipId: "a1",
        sourceId: "A",
        inPts: "1000",
        outPts: "2000",
        videoTimeBase: { n: 1, d: 1000 },
      },
      {
        segmentId: "y",
        clipId: "a1",
        sourceId: "A",
        inPts: "8000",
        outPts: "10000",
        videoTimeBase: { n: 1, d: 1000 },
      },
      {
        segmentId: "y",
        clipId: "b1",
        sourceId: "B",
        inPts: "0",
        outPts: "3000",
        videoTimeBase: { n: 1, d: 90000 },
      },
    ]);
  });

  it("names the source of the clip with one clip, not the virtual source of the request", () => {
    const timeline = createTimelineStore();
    timeline
      .getState()
      .loadSequence(
        [{ id: "a1", sourceId: "A" }],
        [testSource("A")],
        [testSegment("x", "a1", "1000", "a1", "2000")],
      );
    const request = recognitionRequestOf(
      testFacts(timeline, {
        media: { path: "/a.mp4", size: 10, mtime: 1, fileName: "a.mp4" },
      }),
    );
    // The request names the virtual source of the sequence.
    expect(request.scope?.pieces[0]?.sourceId).toBe(timeline.getState().sourceId);
    expect(request.pieces).toEqual([
      {
        segmentId: "x",
        clipId: "a1",
        sourceId: "A",
        inPts: "1000",
        outPts: "2000",
        videoTimeBase: { n: 1, d: 1000 },
      },
    ]);
  });

  it("has no scope and no pieces with no preset, and no pieces with no segment", () => {
    const noPreset = recognitionRequestOf(
      testFacts(twoClipTimeline(), { settings: testSettings([]) }),
    );
    expect(noPreset).toMatchObject({
      segmentCount: 2,
      preset: null,
      scope: null,
      pieces: null,
    });
    const empty = recognitionRequestOf(testFacts(twoClipTimeline([])));
    expect(empty).toMatchObject({ segmentCount: 0, scope: null, pieces: null });
  });

  it("has no pieces when the timeline does not give the pieces of the scope", () => {
    const timeline = twoClipTimeline();
    const { scope } = recognitionRequestOf(testFacts(timeline));
    if (scope === null) {
      throw new Error("no scope");
    }
    const state = timeline.getState();
    // A piece with another In, and a piece with another Out.
    for (const change of [{ inPts: pts("999") }, { outPts: pts("2001") }]) {
      const moved = {
        ...scope,
        pieces: scope.pieces.map((piece, index) =>
          index === 0 ? { ...piece, ...change } : piece,
        ),
      };
      expect(recognitionRequestPieces(state, moved)).toBeNull();
    }
    // One piece more, and one piece less, than the timeline gives.
    expect(
      recognitionRequestPieces(state, {
        ...scope,
        pieces: [...scope.pieces, scope.pieces[0]],
      }),
    ).toBeNull();
    expect(
      recognitionRequestPieces(state, { ...scope, pieces: scope.pieces.slice(0, -1) }),
    ).toBeNull();
    // One id of the request for two sources of clips.
    const merged = {
      ...scope,
      pieces: scope.pieces.map((piece) => ({ ...piece, sourceId: "A" })),
    };
    expect(recognitionRequestPieces(state, merged)).toBeNull();
    // A clip whose source the sequence does not hold.
    expect(
      recognitionRequestPieces(
        { ...state, sequenceSources: { A: testSource("A") } },
        scope,
      ),
    ).toBeNull();
    expect(recognitionRequestPieces(state, scope)).not.toBeNull();
  });
});

describe('a current result (ADR 085, "The result")', () => {
  const timeline = twoClipTimeline();
  const facts = testFacts(timeline);
  const result = resultOf(facts);
  const scopeOf = (changed: RecognitionStoreFacts) =>
    recognitionRequestOf(changed).scope;

  it("is current while the request now has the key of the result", () => {
    expect(isRecognitionResultCurrent(result, scopeOf(facts))).toBe(true);
    // The same audio from another build of the facts.
    expect(isRecognitionResultCurrent(result, scopeOf(testFacts(timeline)))).toBe(true);
  });

  it("is not current with no result or no request", () => {
    expect(isRecognitionResultCurrent(null, scopeOf(facts))).toBe(false);
    expect(isRecognitionResultCurrent(result, null)).toBe(false);
    expect(
      isRecognitionResultCurrent(
        result,
        scopeOf({ ...facts, settings: testSettings([]) }),
      ),
    ).toBe(false);
  });

  it("is not current after a change of a segment", () => {
    const edited = twoClipTimeline([
      TWO_SEGMENTS[0],
      testSegment("y", "a1", "8000", "b1", "3001"),
    ]);
    expect(isRecognitionResultCurrent(result, scopeOf(testFacts(edited)))).toBe(false);
    const reordered = twoClipTimeline([TWO_SEGMENTS[1], TWO_SEGMENTS[0]]);
    expect(isRecognitionResultCurrent(result, scopeOf(testFacts(reordered)))).toBe(
      false,
    );
  });

  it("is not current after a change of the revision or the path of a source", () => {
    const changed = (a: ReturnType<typeof testImported>) =>
      testFacts(timeline, { sources: { ...facts.sources, A: a } });
    expect(
      isRecognitionResultCurrent(
        result,
        scopeOf(changed(testImported("/a.mp4", 11, 1))),
      ),
    ).toBe(false);
    expect(
      isRecognitionResultCurrent(
        result,
        scopeOf(changed(testImported("/a.mp4", 10, 2))),
      ),
    ).toBe(false);
    expect(
      isRecognitionResultCurrent(
        result,
        scopeOf(changed(testImported("/c.mp4", 10, 1))),
      ),
    ).toBe(false);
  });

  it("is not current after a change of the audio stream of a source, and is again after its return", () => {
    const other = testFacts(timeline, { audioOverrides: { B: SECOND_STREAM } });
    expect(isRecognitionResultCurrent(result, scopeOf(other))).toBe(false);
    // An override of the preferred stream reads the same audio.
    const preferred = testFacts(timeline, {
      audioOverrides: {
        B: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
      },
    });
    expect(isRecognitionResultCurrent(result, scopeOf(preferred))).toBe(true);
  });

  it("is not current after a change of the audio of the preset, and stays current after a change that keeps the audio", () => {
    const withPreset = (preset: ReturnType<typeof testPreset>) =>
      testFacts(timeline, { settings: testSettings([preset]) });
    expect(
      isRecognitionResultCurrent(
        result,
        scopeOf(withPreset(testPreset({ audioSampleRate: 16000 }))),
      ),
    ).toBe(false);
    expect(
      isRecognitionResultCurrent(
        result,
        scopeOf(withPreset(testPreset({ audioChannels: "mono" }))),
      ),
    ).toBe(false);
    // The name and the id of the preset, and its video quality, do not change the audio.
    expect(
      isRecognitionResultCurrent(
        result,
        scopeOf(
          withPreset(
            testPreset({
              id: "other",
              name: "Other",
              quality: { kind: "crf", value: 30 },
            }),
          ),
        ),
      ),
    ).toBe(true);
  });
});
