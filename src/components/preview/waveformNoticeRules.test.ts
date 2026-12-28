import { describe, expect, it } from "vitest";
import {
  IDLE_WAVEFORM_SOURCE,
  type WaveformSourceState,
  type WaveformState,
} from "@/features/waveform";
import {
  resolveWaveformNotices,
  WAVEFORM_ERROR_KEYS,
  waveformErrorKey,
  type WaveformNoticeSources,
} from "./waveformNoticeRules";

function state(
  sources: Record<string, Partial<WaveformSourceState>>,
  runningSourceId: string | null = null,
): WaveformState {
  return {
    runningSourceId,
    sources: Object.fromEntries(
      Object.entries(sources).map(([id, source]) => [
        id,
        { ...IDLE_WAVEFORM_SOURCE, ...source },
      ]),
    ),
  };
}

/** The files of these sources in the media store: videos, or audio sources (ADR 109). */
function files(ids: readonly string[], audioOnly?: true): WaveformNoticeSources {
  return Object.fromEntries(
    ids.map((id) => [
      id,
      { fileName: `${id}.flv`, probe: audioOnly === undefined ? {} : { audioOnly } },
    ]),
  );
}

const VIDEOS = files(["s1", "s2", "s3", "s4"]);

describe("resolveWaveformNotices", () => {
  it("warns while a job reads the file, with its progress", () => {
    expect(
      resolveWaveformNotices(
        state({ s1: { phase: "running", cached: false, progress: 0.426 } }, "s1"),
        VIDEOS,
      ),
    ).toEqual([{ kind: "waveform", sourceId: "s1", name: "s1.flv", percent: 42 }]);
    expect(
      resolveWaveformNotices(
        state({ s1: { phase: "running", cached: false, progress: null } }, "s1"),
        VIDEOS,
      ),
    ).toEqual([{ kind: "waveform", sourceId: "s1", name: "s1.flv", percent: null }]);
  });

  it("shows no warning for a cache hit or before the reply of the start", () => {
    expect(
      resolveWaveformNotices(
        state({ s1: { phase: "running", cached: true } }, "s1"),
        VIDEOS,
      ),
    ).toEqual([]);
    expect(
      resolveWaveformNotices(
        state({ s1: { phase: "running", cached: null } }, "s1"),
        VIDEOS,
      ),
    ).toEqual([]);
  });

  it("shows the error of a failed job with its diagnostic text", () => {
    expect(
      resolveWaveformNotices(
        state({
          s2: { phase: "failed", errorCode: "readFailed", errorDetail: "EIO" },
        }),
        VIDEOS,
      ),
    ).toEqual([
      {
        kind: "waveformError",
        sourceId: "s2",
        name: "s2.flv",
        messageKey: WAVEFORM_ERROR_KEYS.readFailed,
        detail: "EIO",
      },
    ]);
  });

  it("shows only the error for an audio source (ADR 109)", () => {
    const notices = resolveWaveformNotices(
      state(
        {
          s1: { phase: "running", cached: false, progress: 0.5 },
          s2: { phase: "failed", errorCode: "decodeFailed" },
        },
        "s1",
      ),
      files(["s1", "s2"], true),
    );
    expect(notices.map((notice) => [notice.kind, notice.sourceId])).toEqual([
      ["waveformError", "s2"],
    ]);
  });

  it("shows nothing for a source that left the media store while its job ends", () => {
    const left = state(
      {
        s1: { phase: "running", cached: false, progress: 0.5 },
        s2: { phase: "failed", errorCode: "decodeFailed" },
      },
      "s1",
    );
    expect(resolveWaveformNotices(left, files(["s2"]))).toMatchObject([
      { name: "s2.flv" },
    ]);
    expect(resolveWaveformNotices(left, {})).toEqual([]);
  });

  it("puts the running job first and hides a closed notice", () => {
    const notices = resolveWaveformNotices(
      state(
        {
          s1: { phase: "failed", errorCode: "busy" },
          s2: { phase: "running", cached: false, progress: 1.4 },
          s3: { phase: "failed", errorCode: "decodeFailed", noticeDismissed: true },
          s4: { phase: "ready" },
        },
        "s2",
      ),
      VIDEOS,
    );
    expect(notices.map((notice) => [notice.kind, notice.sourceId])).toEqual([
      ["waveform", "s2"],
      ["waveformError", "s1"],
    ]);
    expect(notices[0]).toMatchObject({ percent: 100 });
  });
});

describe("waveformErrorKey", () => {
  it("gives each code a whole message", () => {
    expect(waveformErrorKey("ffmpegNotFound")).toBe(WAVEFORM_ERROR_KEYS.ffmpegNotFound);
    expect(waveformErrorKey("sourceChanged")).toBe(WAVEFORM_ERROR_KEYS.sourceChanged);
    expect(waveformErrorKey("sourceUnreadable")).toBe(WAVEFORM_ERROR_KEYS.readFailed);
    expect(waveformErrorKey("spawnFailed")).toBe(WAVEFORM_ERROR_KEYS.decodeFailed);
    expect(waveformErrorKey("busy")).toBe(WAVEFORM_ERROR_KEYS.busy);
    expect(waveformErrorKey("invalidResponse")).toBe(WAVEFORM_ERROR_KEYS.other);
    expect(waveformErrorKey(null)).toBe(WAVEFORM_ERROR_KEYS.other);
  });
});
