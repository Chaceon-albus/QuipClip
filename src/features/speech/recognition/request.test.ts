import { describe, expect, it } from "vitest";
import { createPresetDraft } from "@/features/settings/presetDocument";
import type { Pts } from "@/types/project";
import { buildRecognitionRequest, recognitionStreamsOf } from "./request";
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

describe("the streams of a recognition", () => {
  it("has no video for audio sources only, as in Rust (ADR 109)", () => {
    const audio = { audioOnly: true };
    expect(recognitionStreamsOf([audio, audio])).toBe("audioOnly");
    // Rust refuses a request that writes video from an audio source.
    for (const sources of [[], [{}], [{ audioOnly: false }], [audio, {}]]) {
      expect(recognitionStreamsOf(sources)).toBe("videoAndAudio");
    }
  });
});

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
    // ADR 109: the kind of each source and the streams are those of the scope.
    const audioSources = SCOPE.sources.map((source) => ({
      ...source,
      audioOnly: true,
    }));
    const audio = { ...SCOPE, sources: audioSources, streams: "audioOnly" as const };
    expect(buildRecognitionRequest(audio, "funAsrNano", "ja", 1234)).toEqual({
      ...request,
      sources: audioSources,
      streams: "audioOnly",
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

  it("forbids a download only for a scope that says so", () => {
    const request = buildRecognitionRequest(SCOPE, "appleSpeech", "zh", 1);
    expect(
      buildRecognitionRequest({ ...SCOPE, localOnly: true }, "appleSpeech", "zh", 1),
    ).toEqual({ ...request, localOnly: true });
    const allowed = { ...SCOPE, localOnly: false };
    expect(buildRecognitionRequest(allowed, "appleSpeech", "zh", 1)).not.toHaveProperty(
      "localOnly",
    );
  });
});
