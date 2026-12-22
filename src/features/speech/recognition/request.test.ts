import { describe, expect, it } from "vitest";
import { createPresetDraft } from "@/features/settings/presetDocument";
import type { Pts } from "@/types/project";
import { buildRecognitionRequest } from "./request";
import type { RecognitionScope } from "./types";

const SCOPE: RecognitionScope = {
  sources: [
    {
      id: "a",
      path: "/media/a.mp4",
      expectedRevision: { size: 1, mtime: 2 },
      audioStream: { index: 2, codec: "opus", sampleRate: 48000, channels: 1 },
    },
  ],
  pieces: [{ sourceId: "a", inPts: "0" as Pts, outPts: "9000" as Pts }],
  segmentCount: 1,
  preset: createPresetDraft("p", "P"),
  streams: "videoAndAudio",
  effectiveAudio: { a: { index: 2, codec: "opus", sampleRate: 48000, channels: 1 } },
};

describe("the request of a recognition (ADR 085)", () => {
  it("sends the five fields of the scope, the engine, the language and the number only", () => {
    const request = buildRecognitionRequest(SCOPE, "funAsrNano", "ja", 1234);
    expect(request).toEqual({
      sources: SCOPE.sources,
      pieces: SCOPE.pieces,
      segmentCount: 1,
      preset: SCOPE.preset,
      streams: "videoAndAudio",
      engine: "funAsrNano",
      language: "ja",
      sequence: 1234,
    });
    // The effective streams stay on the page, and a key that a caller adds does not go.
    const wider = { ...SCOPE, outputPath: "/out.mp4" };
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
