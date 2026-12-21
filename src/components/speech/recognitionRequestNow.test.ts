/**
 * The request of a recognition that the main window would make now, the pieces that the result
 * records, the duration of its audio, and the test of a current result (ADR 085, "The result").
 * Save Subtitles reads `isRecognitionResultCurrent`, and the subtitle on the preview reads the test
 * that `createRecognitionResultCurrentTest` makes. The two must give the same answer.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { audioOverrideStore, mediaStore } from "@/features/media";
import type { MediaProbe } from "@/features/media/types";
import { resolveTimecodeDisplay } from "@/features/playback";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import { settingsStore } from "@/features/settings/store";
import { programSegments } from "@/features/sequence/programParts";
import {
  buildRecognitionResult,
  isRecognitionResultCurrent,
  recognitionAudioKey,
  recognitionRequestPieces,
  type SpeechRecognitionResult,
} from "@/features/speech/result";
import { formatSegmentTotal, totalExportSegments } from "@/features/timeline";
import { createTimelineStore, timelineStore } from "@/features/timeline/store";
import { MILLISECONDS_TIMECODE_DISPLAY } from "@/lib/timecode";
import {
  createRecognitionResultCurrentTest,
  formatRecognitionDuration,
  recognitionPresetOf,
  recognitionPresetStateOf,
  recognitionRequestOf,
  subscribeRecognitionStoreFacts,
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

/**
 * The subtitle on the preview finds the piece of a current result by the position of a piece of
 * the program (`ProgramPiece`, ADR 085). `buildProgramParts` counts the pieces of
 * `programSegments`, and a result has the pieces of the request. So the two lists must hold the
 * same pieces in the same order.
 */
describe("the pieces of the request and the pieces of the program (ADR 074, ADR 085)", () => {
  type Timeline = ReturnType<typeof createTimelineStore>;

  const programPieces = (timeline: Timeline) =>
    programSegments(timeline.getState()).flatMap((segment) =>
      segment.pieces.map((piece) => ({
        segmentId: segment.segmentId,
        clipId: piece.clipId,
        sourceId: piece.sourceId,
        inPts: piece.inPts,
        outPts: piece.outPts,
      })),
    );
  const resultPieces = (facts: RecognitionStoreFacts) =>
    resultOf(facts).pieces.map(({ segmentId, clipId, sourceId, inPts, outPts }) => ({
      segmentId,
      clipId,
      sourceId,
      inPts,
      outPts,
    }));
  const places = (timeline: Timeline) =>
    programPieces(timeline).map((piece) => [piece.segmentId, piece.clipId]);

  /** One clip with two segments, and the facts of its request. */
  function oneClip() {
    const timeline = createTimelineStore();
    timeline
      .getState()
      .loadSequence(
        [{ id: "a1", sourceId: "A" }],
        [testSource("A")],
        [
          testSegment("x", "a1", "1000", "a1", "2000"),
          testSegment("y", "a1", "4000", "a1", "6000"),
        ],
      );
    const media = { path: "/a.mp4", size: 10, mtime: 1, fileName: "a.mp4" };
    return { timeline, facts: () => testFacts(timeline, { media }) };
  }

  it("are the same for one clip", () => {
    const { timeline, facts } = oneClip();
    expect(places(timeline)).toEqual([
      ["x", "a1"],
      ["y", "a1"],
    ]);
    expect(resultPieces(facts())).toEqual(programPieces(timeline));
  });

  it("are the same for several clips with a segment that crosses a junction", () => {
    const timeline = twoClipTimeline();
    expect(places(timeline)).toEqual([
      ["x", "a1"],
      ["y", "a1"],
      ["y", "b1"],
    ]);
    expect(resultPieces(testFacts(timeline))).toEqual(programPieces(timeline));
  });

  it("are the same for an export order that is not the order of the timeline", () => {
    const several = twoClipTimeline();
    several.getState().reorderExportSegments(["y", "x"]);
    expect(places(several)).toEqual([
      ["y", "a1"],
      ["y", "b1"],
      ["x", "a1"],
    ]);
    expect(resultPieces(testFacts(several))).toEqual(programPieces(several));

    const one = oneClip();
    one.timeline.getState().reorderExportSegments(["y", "x"]);
    expect(places(one.timeline)).toEqual([
      ["y", "a1"],
      ["x", "a1"],
    ]);
    expect(resultPieces(one.facts())).toEqual(programPieces(one.timeline));
  });
});

describe("the subscription to the facts of the request", () => {
  // The function follows the stores of the page, so each test puts them back.
  const initial = {
    timeline: timelineStore.getState(),
    media: mediaStore.getState(),
    attached: attachedMediaStore.getState(),
    overrides: audioOverrideStore.getState(),
    settings: settingsStore.getState(),
  };
  let end = (): void => undefined;
  let listener = vi.fn();

  /** The fields of the test timeline with no action: its actions change the test timeline. */
  const testTimelineFields = () =>
    Object.fromEntries(
      Object.entries(twoClipTimeline().getState()).filter(
        ([, value]) => typeof value !== "function",
      ),
    );

  beforeEach(() => {
    timelineStore.setState(testTimelineFields());
    mediaStore.setState({ sources: testFacts(twoClipTimeline()).sources });
    settingsStore.setState({ settings: testSettings(), status: "ready" });
    listener = vi.fn();
    end = subscribeRecognitionStoreFacts(listener);
  });
  afterEach(() => {
    end();
    timelineStore.setState(initial.timeline, true);
    mediaStore.setState(initial.media, true);
    attachedMediaStore.setState(initial.attached, true);
    audioOverrideStore.setState(initial.overrides, true);
    settingsStore.setState(initial.settings, true);
  });

  const changes: readonly [string, () => void][] = [
    [
      "the audio stream of a source",
      () => audioOverrideStore.getState().replaceOverrides({ B: SECOND_STREAM }),
    ],
    [
      "the preset",
      () => settingsStore.setState({ settings: testSettings([testPreset()]) }),
    ],
    ["the state of the settings", () => settingsStore.setState({ status: "error" })],
    ["the segments", () => timelineStore.getState().reorderExportSegments(["y", "x"])],
    [
      "a file",
      () =>
        mediaStore.setState((state) => ({
          sources: { ...state.sources, B: testImported("/b.mov", 21, 2) },
        })),
    ],
    ["the attached clip", () => timelineStore.getState().setAttachedClip("b1")],
    ["the attached media", () => attachedMediaStore.setState({ media: null })],
  ];

  it.each(changes)(
    "calls the listener after a change of %s, and not after its end",
    (_name, change) => {
      change();
      expect(listener).toHaveBeenCalled();
      const calls = listener.mock.calls.length;
      end();
      timelineStore.setState({ clips: [] });
      audioOverrideStore.getState().replaceOverrides({});
      settingsStore.setState({ settings: null });
      expect(listener).toHaveBeenCalledTimes(calls);
    },
  );

  it("does not call the listener after a change that the request does not read", () => {
    timelineStore.setState({ currentSegmentId: "x" });
    mediaStore.setState({ status: "loading" });
    settingsStore.setState((state) => ({ ...state }));
    expect(listener).not.toHaveBeenCalled();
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

  it("is tested with one build of the request for each change of a fact (createRecognitionResultCurrentTest)", () => {
    let now = facts;
    // The request reads the segments of the timeline each time that it is built.
    let builds = 0;
    const counted = (from: RecognitionStoreFacts): RecognitionStoreFacts => ({
      ...from,
      timeline: Object.defineProperty({ ...from.timeline }, "sequenceSegments", {
        get: () => {
          builds += 1;
          return from.timeline.sequenceSegments;
        },
      }),
    });
    const isCurrent = createRecognitionResultCurrentTest(() => counted(now));
    expect(isCurrent(result)).toBe(true);
    const first = builds;
    expect(isCurrent(result)).toBe(true);
    // The second call reads the field one time, to compare it, and builds no request.
    expect(builds - first).toBe(1);
    expect(first).toBeGreaterThan(1);

    // The test keeps no result: another result with the same facts builds no request, and each
    // result gets its own answer.
    expect(isCurrent({ ...result, audioKey: "other" })).toBe(false);
    expect(isCurrent({ ...result, cues: [] })).toBe(true);
    expect(isCurrent(result)).toBe(true);
    expect(builds - first).toBe(4);

    // Each change of a fact counts, and so does its return.
    const oneMore = twoClipTimeline([
      TWO_SEGMENTS[0],
      testSegment("y", "a1", "8000", "b1", "3001"),
    ]);
    const changes: readonly RecognitionStoreFacts[] = [
      testFacts(oneMore),
      { ...facts, sources: { ...facts.sources, A: testImported("/a.mp4", 11, 1) } },
      { ...facts, audioOverrides: { B: SECOND_STREAM } },
      { ...facts, settings: testSettings([]) },
    ];
    for (const change of changes) {
      now = change;
      expect(isCurrent(result)).toBe(false);
      now = facts;
      expect(isCurrent(result)).toBe(true);
    }
  });

  it("has the answer of isRecognitionResultCurrent in the test for a caller that asks often", () => {
    const other = { ...result, audioKey: "other" };
    for (const now of [facts, { ...facts, settings: testSettings([]) }]) {
      const isCurrent = createRecognitionResultCurrentTest(() => now);
      for (const asked of [result, other]) {
        expect(isCurrent(asked)).toBe(isRecognitionResultCurrent(asked, scopeOf(now)));
      }
    }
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
