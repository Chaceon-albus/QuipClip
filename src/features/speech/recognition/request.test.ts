import { describe, expect, it } from "vitest";
import type { LoudnessScope } from "@/features/loudness/types";
import { createPresetDraft } from "@/features/settings/presetDocument";
import type { Pts } from "@/types/project";
import { buildRecognitionRequest, recognitionScopeOf } from "./request";

const MEASUREMENT: LoudnessScope = {
  sources: [
    {
      id: "a",
      path: "/media/a.mp4",
      expectedRevision: { size: 1, mtime: 2 },
      audioStream: { index: 2, codec: "opus", sampleRate: 48000, channels: 1 },
    },
  ],
  pieces: [
    { sourceId: "a", inPts: "0" as Pts, outPts: "9000" as Pts },
    { sourceId: "a", inPts: "18000" as Pts, outPts: "27000" as Pts },
  ],
  segmentCount: 2,
  preset: createPresetDraft("p", "P"),
  streams: "audioOnly",
  effectiveAudio: { a: { index: 2, codec: "opus", sampleRate: 48000, channels: 1 } },
};

describe("the request of a recognition (ADR 085)", () => {
  it("reads the scope of the measurement with the streams videoAndAudio", () => {
    const scope = recognitionScopeOf(MEASUREMENT);
    expect(scope).toEqual({ ...MEASUREMENT, streams: "videoAndAudio" });
  });

  it("sends the five fields of the scope, the engine, the language and the number only", () => {
    const scope = recognitionScopeOf(MEASUREMENT);
    const request = buildRecognitionRequest(scope, "funAsrNano", "ja", 1234);
    expect(request).toEqual({
      sources: MEASUREMENT.sources,
      pieces: MEASUREMENT.pieces,
      segmentCount: 2,
      preset: MEASUREMENT.preset,
      streams: "videoAndAudio",
      engine: "funAsrNano",
      language: "ja",
      sequence: 1234,
    });
    // The effective streams stay on the page, and a key that a caller adds does not go.
    const wider = { ...scope, outputPath: "/out.mp4" };
    expect(
      Object.keys(buildRecognitionRequest(wider, "appleSpeech", "zh", 1)).sort(),
    ).toEqual([
      "engine",
      "language",
      "pieces",
      "preset",
      "segmentCount",
      "sequence",
      "sources",
      "streams",
    ]);
  });
});
