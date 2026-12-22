/** The video that the Recognize Speech dialog recognizes (ADR 091). */

import { describe, expect, it } from "vitest";
import { RECOGNITION_PRESET } from "@/features/speech/recognition/video";
import { recognizedAudioKey } from "@/features/speech/result";
import type { TickCount } from "@/types/project";
import { recognizeSpeechVideoOf } from "./recognizeSpeechVideo";
import { pts, SECOND_STREAM, testImported } from "./speechTestSupport";

const MEDIA = testImported("/a.mp4", 10, 1);

describe("the video of the dialog", () => {
  it("has the scope, the key, the start and the time base of the request", () => {
    const video = recognizeSpeechVideoOf("A", MEDIA, SECOND_STREAM, "milliseconds");
    expect(video).toMatchObject({
      audioKey: recognizedAudioKey(MEDIA, SECOND_STREAM),
      videoStartPts: "0",
      videoTimeBase: { n: 1, d: 1000 },
    });
    expect(video?.scope).toMatchObject({
      sources: [{ id: "A", path: "/a.mp4", audioStream: SECOND_STREAM }],
      pieces: [{ sourceId: "A", inPts: "0", outPts: "10000" }],
      segmentCount: 1,
      preset: RECOGNITION_PRESET,
    });
  });

  it("shows the duration in the timecode format of the source", () => {
    const durationOf = (
      media: typeof MEDIA,
      format: "milliseconds" | "frames",
    ): string | undefined =>
      recognizeSpeechVideoOf("A", media, undefined, format)?.duration;
    expect(durationOf(MEDIA, "milliseconds")).toBe("00:00:10.000");
    expect(durationOf(MEDIA, "frames")).toBe("00:00:10:00");
    // The duration does not depend on the start.
    const later = testImported("/a.mp4", 10, 1, {
      videoStartPts: pts("-500"),
      videoEndPts: pts("9540"),
    });
    expect(durationOf(later, "milliseconds")).toBe("00:00:10.040");
    expect(durationOf(later, "frames")).toBe("00:00:10:01");
    // A source with a variable frame rate has milliseconds only.
    const variable = testImported("/a.mp4", 10, 1, { avgFrameRate: { n: 24, d: 1 } });
    expect(durationOf(variable, "frames")).toBe("00:00:10.000");
  });

  it("shows an approximate duration when the probe gives no exact end", () => {
    const approximate = testImported("/a.mkv", 10, 1, {
      videoEndPts: null,
      videoDurationTicks: null,
      approximateDurationSeconds: 62.5,
    });
    expect(
      recognizeSpeechVideoOf("A", approximate, undefined, "milliseconds")?.duration,
    ).toBe("00:01:02.500");
  });

  it("is null for a video with no known length, and for a source that the page does not hold", () => {
    const zero = testImported("/a.mp4", 10, 1, {
      videoEndPts: pts("0"),
      videoDurationTicks: "0" as TickCount,
      approximateDurationSeconds: 0,
    });
    const noStart = testImported("/a.mp4", 10, 1, { videoStartPts: null });
    for (const media of [zero, noStart, undefined]) {
      expect(recognizeSpeechVideoOf("A", media, undefined, "milliseconds")).toBeNull();
    }
  });
});
