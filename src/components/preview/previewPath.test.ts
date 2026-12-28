import { describe, expect, it, vi } from "vitest";
import { previewAudioStreamOf } from "@/features/media";
import type { Pts, TickCount } from "@/types/project";
import {
  choosePreviewPath,
  previewPathOfMedia,
  type PreviewPathProbe,
} from "./previewPath";

const FLV: PreviewPathProbe = {
  formatNames: ["flv"],
  videoCodec: "h264",
  approximateDurationSeconds: 240.04,
  videoStartPts: "1234567" as Pts,
  videoTimeBase: { n: 1, d: 1000 },
  videoDurationTicks: "240040" as TickCount,
};

/** The audio stream of the FLV that the windows read. */
const AAC = { codec: "aac" };

/** The answers of WKWebView in ADR 046 measurement 15. */
function webKit(type: string): boolean {
  return /avc1|hev1|mp4a\.40|ac-3|ec-3|flac/.test(type);
}

describe("choosePreviewPath", () => {
  it("plays an FLV through remux windows with its AAC copied", () => {
    expect(
      choosePreviewPath({
        probe: FLV,
        audioStream: AAC,
        fileName: "live.flv",
        platform: "macos",
        isTypeSupported: webKit,
      }),
    ).toEqual({
      kind: "mediaSource",
      container: "flv",
      audio: "copy",
      videoStartSeconds: 1234.567,
      durationSeconds: 240.04,
    });
  });

  it("transcodes MP3 and audio that the web view refuses, and leaves out no audio", () => {
    const path = (codec: string | null, hasAudio = true) =>
      choosePreviewPath({
        probe: FLV,
        audioStream: hasAudio ? { codec } : null,
        fileName: "a.flv",
        platform: "macos",
        isTypeSupported: webKit,
      });
    expect(path("mp3")).toMatchObject({ audio: "transcode" });
    expect(path("opus")).toMatchObject({ audio: "transcode" });
    expect(path("nellymoser")).toMatchObject({ audio: "transcode" });
    expect(path(null)).toMatchObject({ audio: "transcode" });
    expect(path("eac3")).toMatchObject({ audio: "copy" });
    expect(path(null, false)).toMatchObject({ audio: "omit" });
  });

  it("plays an MP4 whose picture changes through windows, and each other MP4 itself", () => {
    const path = (changesPicture?: boolean, videoCodec = "h264") =>
      choosePreviewPath({
        probe: { ...FLV, formatNames: ["mov", "mp4"], videoCodec },
        audioStream: AAC,
        changesPicture,
        fileName: "copy.mp4",
        platform: "macos",
        isTypeSupported: webKit,
      });
    expect(path(true)).toEqual({
      kind: "mediaSource",
      container: "mp4",
      audio: "copy",
      videoStartSeconds: 1234.567,
      durationSeconds: 240.04,
    });
    expect(path(false)).toEqual({ kind: "native" });
    expect(path()).toEqual({ kind: "native" });
    // The other rules hold too.
    expect(path(true, "prores")).toEqual({ kind: "native" });
  });

  it("reads the mark of the import for an open file", () => {
    vi.stubGlobal("MediaSource", { isTypeSupported: () => true });
    const media = {
      probe: { ...FLV, formatNames: ["mov", "mp4"] },
      fileName: "copy.mp4",
    };
    const marked = { ...media, changesPicture: true };
    expect(previewPathOfMedia(marked, AAC)).toMatchObject({ container: "mp4" });
    expect(previewPathOfMedia(media, AAC)).toEqual({ kind: "native" });
    vi.unstubAllGlobals();
  });

  it("takes MPEG-TS everywhere and Matroska on macOS only", () => {
    const path = (
      formatNames: string[],
      fileName: string,
      platform: "macos" | "windows",
    ) => {
      const chosen = choosePreviewPath({
        probe: { ...FLV, formatNames },
        audioStream: AAC,
        fileName,
        platform,
        isTypeSupported: webKit,
      });
      return chosen.kind === "mediaSource" ? chosen : null;
    };
    expect(path(["mpegts"], "a.ts", "windows")).toMatchObject({ container: "mpegTs" });
    expect(path(["matroska", "webm"], "a.mkv", "macos")).toMatchObject({
      container: "matroska",
    });
    expect(path(["matroska", "webm"], "a.mkv", "windows")).toBeNull();
    expect(path(["matroska", "webm"], "a.webm", "macos")).toBeNull();
  });

  it("leaves every other source to the native element", () => {
    const kind = (
      probe: Partial<PreviewPathProbe>,
      supported: typeof webKit | null = webKit,
    ) =>
      choosePreviewPath({
        probe: { ...FLV, ...probe },
        audioStream: AAC,
        fileName: "a.flv",
        platform: "macos",
        isTypeSupported: supported,
      }).kind;
    expect(kind({ formatNames: ["mov", "mp4", "m4a"] })).toBe("native");
    expect(kind({ formatNames: ["avi"] })).toBe("native");
    expect(kind({ formatNames: ["asf"] })).toBe("native");
    expect(kind({}, null)).toBe("native");
    expect(kind({ videoCodec: "vp6f" })).toBe("native");
    expect(kind({ videoCodec: "hevc" }, (type) => !type.includes("hev1"))).toBe(
      "native",
    );
    expect(kind({ approximateDurationSeconds: null })).toBe("native");
    expect(kind({ videoStartPts: null })).toBe("native");
    expect(
      kind({}, () => {
        throw new Error("not supported");
      }),
    ).toBe("native");
  });

  it("decides the audio from the stream that the windows read, not the first stream", () => {
    // A Matroska file whose first audio stream is AAC and whose preferred stream is MP3: the
    // windows map the preferred stream, so they transcode it (ADR 070).
    const audioStreams = [
      {
        index: 1,
        codec: "aac",
        sampleRate: 48000,
        channels: 2,
        default: false,
        language: null,
        title: null,
      },
      {
        index: 2,
        codec: "mp3",
        sampleRate: 44100,
        channels: 2,
        default: true,
        language: null,
        title: null,
      },
    ];
    const audio = { index: 2, codec: "mp3", sampleRate: 44100, channels: 2 };
    const probe = { ...FLV, formatNames: ["matroska", "webm"], audio, audioStreams };
    expect(
      choosePreviewPath({
        probe,
        audioStream: previewAudioStreamOf(probe, undefined),
        fileName: "two-tracks.mkv",
        platform: "macos",
        isTypeSupported: webKit,
      }),
    ).toMatchObject({ kind: "mediaSource", audio: "transcode" });
    // With an override of the AAC stream, the windows map that stream and copy it.
    const override = { index: 1, codec: "aac", sampleRate: 48000, channels: 2 };
    expect(
      choosePreviewPath({
        probe,
        audioStream: previewAudioStreamOf(probe, override),
        fileName: "two-tracks.mkv",
        platform: "macos",
        isTypeSupported: webKit,
      }),
    ).toMatchObject({ kind: "mediaSource", audio: "copy" });
  });

  it.each([
    ["macos", webKit],
    ["windows", null],
  ] as const)(
    "plays an audio source with its own player on %s (ADR 109)",
    (platform, isTypeSupported) => {
      const probe: PreviewPathProbe = {
        ...FLV,
        audioOnly: true,
        formatNames: ["mov", "mp4", "m4a"],
        videoCodec: "",
        videoTimeBase: { n: 1, d: 44_100 },
        videoStartPts: "0" as Pts,
        videoDurationTicks: "441000" as TickCount,
      };
      const choose = (input: PreviewPathProbe) =>
        choosePreviewPath({
          probe: input,
          audioStream: AAC,
          fileName: "voice.m4a",
          platform,
          isTypeSupported,
        });
      const path = choose(probe);
      expect(path.kind === "audio" && path.timeline.durationSeconds).toBe(10);
      // No source of the page is like this.
      expect(choose({ ...probe, videoDurationTicks: null })).toEqual({
        kind: "native",
      });
    },
  );

  it("takes HEVC where the web view accepts it", () => {
    expect(
      choosePreviewPath({
        probe: { ...FLV, videoCodec: "hevc" },
        audioStream: AAC,
        fileName: "a.flv",
        platform: "windows",
        isTypeSupported: webKit,
      }).kind,
    ).toBe("mediaSource");
  });
});
