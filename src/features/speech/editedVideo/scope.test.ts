/**
 * The scope of the edited video (ADR 091, "The times of the edited video").
 * `components/speech/editedVideoRequest.test.ts` tests its pieces over a timeline.
 */

import { describe, expect, it } from "vitest";
import type { LoudnessScope } from "@/features/loudness/types";
import { createPresetDraft } from "@/features/settings/presetDocument";
import type { Pts } from "@/types/project";
import { editedVideoScopeOf } from "./scope";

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

describe("the scope of the edited video", () => {
  it("is the scope of the measurement with the streams videoAndAudio", () => {
    expect(editedVideoScopeOf(MEASUREMENT)).toEqual({
      ...MEASUREMENT,
      streams: "videoAndAudio",
    });
  });

  it("has only audio for audio sources, whatever the streams of the measurement (ADR 109)", () => {
    const sources = MEASUREMENT.sources.map((source) => ({
      ...source,
      audioOnly: true,
    }));
    for (const streams of ["audioOnly", "videoAndAudio"] as const) {
      expect(editedVideoScopeOf({ ...MEASUREMENT, sources, streams })).toEqual({
        ...MEASUREMENT,
        sources,
        streams: "audioOnly",
      });
    }
  });
});
