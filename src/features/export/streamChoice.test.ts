import { afterEach, describe, expect, it, vi } from "vitest";
import { createMediaStore, mediaStore } from "@/features/media/store";
import type { AudioProbe, ImportMediaResult } from "@/features/media/types";
import { PRESET_CONTAINERS } from "@/features/settings/types";
import type { FrameCount, Pts, TickCount } from "@/types/project";
import {
  BOTH_EXPORT_STREAMS,
  bindStreamChoiceToMedia,
  createExportStreamChoiceStore,
  exportOutputExtension,
  exportStreamChoiceStore,
  presetAdjustGainBasis,
  resolveAdjustGain,
  resolveExportStreams,
  sourceHasAudio,
  type AdjustGainBasis,
  type ExportStreamChoice,
} from "./streamChoice";
import { EXPORT_STREAMS } from "./types";

const STEREO: AudioProbe = { index: 1, codec: "aac", sampleRate: 48000, channels: 2 };

function createMediaResult(
  fileName: string,
  audio: AudioProbe | null,
): ImportMediaResult {
  return {
    path: `/media/${fileName}`,
    fileName,
    size: 1048576,
    mtime: 1724976000,
    probe: {
      formatNames: ["mov", "mp4"],
      formatLongName: "QuickTime / MOV",
      formatStartTime: null,
      videoCodec: "h264",
      videoProfile: "High",
      pixelFormat: "yuv420p",
      bitDepth: 8,
      width: 1920,
      height: 1080,
      videoStreamIndex: 0,
      videoTimeBase: { n: 1, d: 90000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "900000" as TickCount,
      approximateDurationSeconds: 10.0,
      avgFrameRate: { n: 30, d: 1 },
      rFrameRate: { n: 30, d: 1 },
      reportedFrameCount: "300" as FrameCount,
      sampleAspectRatio: null,
      rotation: 0,
      videoEndPts: null,
      audio,
    },
  };
}

const VIDEO_ONLY: ExportStreamChoice = { video: true, audio: false };
const AUDIO_ONLY: ExportStreamChoice = { video: false, audio: true };
const NEITHER: ExportStreamChoice = { video: false, audio: false };

describe("sourceHasAudio", () => {
  it("is true for a probe with an audio stream, and false for a probe without one", () => {
    expect(sourceHasAudio({ audio: STEREO })).toBe(true);
    expect(sourceHasAudio({ audio: null })).toBe(false);
  });

  it("is true with no source, because nothing says that the audio is missing", () => {
    expect(sourceHasAudio(null)).toBe(true);
  });
});

describe("resolveExportStreams", () => {
  it.each([
    [BOTH_EXPORT_STREAMS, "videoAndAudio"],
    [VIDEO_ONLY, "videoOnly"],
    [AUDIO_ONLY, "audioOnly"],
    // The store never holds this choice. It still names one stream.
    [NEITHER, "videoOnly"],
  ] as const)("gives %o for a source with audio as %s", (choice, streams) => {
    expect(resolveExportStreams(choice, true)).toBe(streams);
  });

  it.each([BOTH_EXPORT_STREAMS, VIDEO_ONLY, AUDIO_ONLY, NEITHER])(
    "gives the video only for a source with no audio, whatever the choice (%o)",
    (choice) => {
      expect(resolveExportStreams(choice, false)).toBe("videoOnly");
    },
  );

  it("names a value of the wire contract for every input", () => {
    for (const choice of [BOTH_EXPORT_STREAMS, VIDEO_ONLY, AUDIO_ONLY, NEITHER]) {
      for (const hasAudio of [true, false]) {
        expect(EXPORT_STREAMS).toContain(resolveExportStreams(choice, hasAudio));
      }
    }
  });
});

describe("exportOutputExtension", () => {
  it.each([
    ["mp4", "videoAndAudio", "mp4"],
    ["mov", "videoAndAudio", "mov"],
    ["mkv", "videoAndAudio", "mkv"],
    ["mp4", "videoOnly", "mp4"],
    ["mov", "videoOnly", "mov"],
    ["mkv", "videoOnly", "mkv"],
    ["mp4", "audioOnly", "m4a"],
    ["mov", "audioOnly", "m4a"],
    ["mkv", "audioOnly", "mka"],
  ] as const)(
    "gives a %s preset with %s the extension %s",
    (container, streams, ext) => {
      expect(exportOutputExtension(container, streams)).toBe(ext);
    },
  );

  it("covers every container", () => {
    for (const container of PRESET_CONTAINERS) {
      expect(exportOutputExtension(container, "audioOnly")).toMatch(/^m4a$|^mka$/);
    }
  });
});

describe("createExportStreamChoiceStore", () => {
  it("starts with both streams on", () => {
    expect(createExportStreamChoiceStore().getState().choice).toStrictEqual({
      video: true,
      audio: true,
    });
  });

  it("turns one stream off and on again", () => {
    const store = createExportStreamChoiceStore();
    store.getState().setStream("audio", false);
    expect(store.getState().choice).toStrictEqual(VIDEO_ONLY);
    store.getState().setStream("audio", true);
    expect(store.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);
    store.getState().setStream("video", false);
    expect(store.getState().choice).toStrictEqual(AUDIO_ONLY);
  });

  it("keeps the last stream that is on", () => {
    const store = createExportStreamChoiceStore();
    store.getState().setStream("video", false);
    store.getState().setStream("audio", false);
    expect(store.getState().choice).toStrictEqual(AUDIO_ONLY);

    store.getState().setStream("video", true);
    store.getState().setStream("audio", false);
    store.getState().setStream("video", false);
    expect(store.getState().choice).toStrictEqual(VIDEO_ONLY);
  });

  it("notifies no listener for a change that changes nothing", () => {
    const store = createExportStreamChoiceStore(VIDEO_ONLY);
    const listener = vi.fn();
    store.subscribe(listener);
    store.getState().setStream("video", true);
    store.getState().setStream("audio", false);
    store.getState().setStream("video", false);
    expect(listener).not.toHaveBeenCalled();
  });

  it("turns both streams on at a reset", () => {
    const store = createExportStreamChoiceStore(AUDIO_ONLY);
    store.getState().reset();
    expect(store.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);
    const listener = vi.fn();
    store.subscribe(listener);
    store.getState().reset();
    expect(listener).not.toHaveBeenCalled();
  });

  it("starts with the copy of the audio off, and turns it on and off", () => {
    const store = createExportStreamChoiceStore();
    expect(store.getState().copyAudio).toBe(false);
    store.getState().setCopyAudio(true);
    expect(store.getState().copyAudio).toBe(true);
    store.getState().setCopyAudio(false);
    expect(store.getState().copyAudio).toBe(false);
  });

  it("keeps the copy of the audio while a stream changes, and turns it off at a reset", () => {
    const store = createExportStreamChoiceStore();
    store.getState().setCopyAudio(true);
    store.getState().setStream("video", false);
    expect(store.getState().copyAudio).toBe(true);
    store.getState().setStream("video", true);

    // A reset with both streams on still turns the copy off.
    store.getState().reset();
    expect(store.getState().copyAudio).toBe(false);
    expect(store.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);
  });

  it("notifies no listener for a copy that changes nothing", () => {
    const store = createExportStreamChoiceStore(BOTH_EXPORT_STREAMS, true);
    const listener = vi.fn();
    store.subscribe(listener);
    store.getState().setCopyAudio(true);
    expect(listener).not.toHaveBeenCalled();
  });

  it("never holds the Adjust switch and the copy both on (ADR 061)", () => {
    const store = createExportStreamChoiceStore();
    expect(store.getState().adjustGain).toBe(false);
    // A turn of Adjust to on turns the copy off, also a copy that the step does not offer now.
    store.getState().setCopyAudio(true);
    store.getState().setAdjustGain(true);
    expect(store.getState()).toMatchObject({ adjustGain: true, copyAudio: false });
    // A turn of the copy to on does nothing while Adjust is on, and notifies no listener.
    const listener = vi.fn();
    const unsubscribe = store.subscribe(listener);
    store.getState().setCopyAudio(true);
    expect(store.getState().copyAudio).toBe(false);
    expect(listener).not.toHaveBeenCalled();
    unsubscribe();
    // Adjust off keeps the copy off, and the copy can then turn on.
    store.getState().setAdjustGain(false);
    expect(store.getState()).toMatchObject({ adjustGain: false, copyAudio: false });
    store.getState().setCopyAudio(true);
    expect(store.getState().copyAudio).toBe(true);
    // Both on at the start: the copy gives way.
    expect(
      createExportStreamChoiceStore(BOTH_EXPORT_STREAMS, true, true).getState(),
    ).toMatchObject({ adjustGain: true, copyAudio: false });
  });

  it("turns the Adjust switch off at a reset, and notifies no listener for no change", () => {
    const store = createExportStreamChoiceStore();
    store.getState().setAdjustGain(true);
    const listener = vi.fn();
    store.subscribe(listener);
    store.getState().setAdjustGain(true);
    expect(listener).not.toHaveBeenCalled();
    store.getState().reset();
    expect(store.getState().adjustGain).toBe(false);
  });
});

describe("the default of the Adjust switch (ADR 080)", () => {
  const FLAC_ON: AdjustGainBasis = { presetId: "flac", byDefault: true };
  const FLAC_OFF: AdjustGainBasis = { presetId: "flac", byDefault: false };
  const H264_OFF: AdjustGainBasis = { presetId: "h264", byDefault: false };

  it("reads the basis of a preset from its id and its default", () => {
    expect(
      presetAdjustGainBasis({ id: "flac", adjustAudioGainByDefault: true }),
    ).toStrictEqual(FLAC_ON);
    expect(
      presetAdjustGainBasis({ id: "h264", adjustAudioGainByDefault: false }),
    ).toStrictEqual(H264_OFF);
  });

  it("resolves to the default of a preset whose default the store did not take", () => {
    // A store after a reset holds no basis, so each preset gives its own default.
    const reset = { adjustGain: false, adjustGainBasis: null };
    expect(resolveAdjustGain(reset, FLAC_ON)).toBe(true);
    expect(resolveAdjustGain(reset, H264_OFF)).toBe(false);
    // A store that took the default of another preset, or another default of the same preset.
    expect(
      resolveAdjustGain({ adjustGain: false, adjustGainBasis: H264_OFF }, FLAC_ON),
    ).toBe(true);
    expect(
      resolveAdjustGain({ adjustGain: true, adjustGainBasis: FLAC_ON }, FLAC_OFF),
    ).toBe(false);
    // An equal basis that is another object is the same basis.
    expect(
      resolveAdjustGain(
        { adjustGain: false, adjustGainBasis: FLAC_ON },
        { presetId: "flac", byDefault: true },
      ),
    ).toBe(false);
  });

  it("resolves to the switch of the store for its own basis, and with no preset", () => {
    expect(
      resolveAdjustGain({ adjustGain: false, adjustGainBasis: FLAC_ON }, FLAC_ON),
    ).toBe(false);
    expect(
      resolveAdjustGain({ adjustGain: true, adjustGainBasis: H264_OFF }, H264_OFF),
    ).toBe(true);
    expect(resolveAdjustGain({ adjustGain: true, adjustGainBasis: null }, null)).toBe(
      true,
    );
    expect(
      resolveAdjustGain({ adjustGain: false, adjustGainBasis: FLAC_ON }, null),
    ).toBe(false);
  });

  it("resolves to the switch of the store while the save panel freezes it (ADR 061)", () => {
    expect(
      resolveAdjustGain(
        { adjustGain: false, adjustGainBasis: H264_OFF },
        FLAC_ON,
        true,
      ),
    ).toBe(false);
    expect(
      resolveAdjustGain({ adjustGain: true, adjustGainBasis: null }, H264_OFF, true),
    ).toBe(true);
    expect(
      resolveAdjustGain(
        { adjustGain: false, adjustGainBasis: H264_OFF },
        FLAC_ON,
        false,
      ),
    ).toBe(true);
  });

  it("takes the default of a preset once, so that a turn by the user stays", () => {
    const store = createExportStreamChoiceStore();
    expect(store.getState().adjustGainBasis).toBeNull();
    store.getState().adoptAdjustGainDefault(FLAC_ON);
    expect(store.getState()).toMatchObject({
      adjustGain: true,
      adjustGainBasis: FLAC_ON,
    });

    // The user turns the switch off. The same default again changes nothing.
    store.getState().setAdjustGain(false, { presetId: "flac", byDefault: true });
    const listener = vi.fn();
    const unsubscribe = store.subscribe(listener);
    store.getState().adoptAdjustGainDefault({ presetId: "flac", byDefault: true });
    expect(store.getState().adjustGain).toBe(false);
    expect(listener).not.toHaveBeenCalled();
    unsubscribe();

    // Another preset gives its default, and the first preset then gives its default again.
    store.getState().adoptAdjustGainDefault(H264_OFF);
    expect(store.getState()).toMatchObject({
      adjustGain: false,
      adjustGainBasis: H264_OFF,
    });
    store.getState().adoptAdjustGainDefault(FLAC_ON);
    expect(store.getState()).toMatchObject({
      adjustGain: true,
      adjustGainBasis: FLAC_ON,
    });

    // A changed default of the same preset is a new basis.
    store.getState().adoptAdjustGainDefault(FLAC_OFF);
    expect(store.getState()).toMatchObject({
      adjustGain: false,
      adjustGainBasis: FLAC_OFF,
    });
  });

  it("turns the copy off for a default that is on, and keeps it for a default that is off", () => {
    const store = createExportStreamChoiceStore();
    store.getState().setCopyAudio(true);
    store.getState().adoptAdjustGainDefault(H264_OFF);
    expect(store.getState()).toMatchObject({ adjustGain: false, copyAudio: true });
    store.getState().adoptAdjustGainDefault(FLAC_ON);
    expect(store.getState()).toMatchObject({ adjustGain: true, copyAudio: false });
  });

  it("records the basis of a turn by the user, and keeps the basis of a turn without one", () => {
    const store = createExportStreamChoiceStore();
    store.getState().setAdjustGain(true, H264_OFF);
    expect(store.getState()).toMatchObject({
      adjustGain: true,
      adjustGainBasis: H264_OFF,
    });
    store.getState().setAdjustGain(false);
    expect(store.getState()).toMatchObject({
      adjustGain: false,
      adjustGainBasis: H264_OFF,
    });
    // The same switch with another basis is a change: the store records the basis.
    store.getState().setAdjustGain(false, FLAC_ON);
    expect(store.getState()).toMatchObject({
      adjustGain: false,
      adjustGainBasis: FLAC_ON,
    });
  });

  it("clears the basis at a reset, so that the next preset gives its default again", () => {
    const store = createExportStreamChoiceStore();
    store.getState().adoptAdjustGainDefault(FLAC_ON);
    store.getState().setAdjustGain(false, FLAC_ON);
    store.getState().reset();
    expect(store.getState()).toMatchObject({
      adjustGain: false,
      adjustGainBasis: null,
    });
    expect(resolveAdjustGain(store.getState(), FLAC_ON)).toBe(true);
    // A store with a basis and nothing else to reset still clears the basis.
    const off = createExportStreamChoiceStore(
      BOTH_EXPORT_STREAMS,
      false,
      false,
      H264_OFF,
    );
    off.getState().reset();
    expect(off.getState().adjustGainBasis).toBeNull();
  });
});

describe("bindStreamChoiceToMedia", () => {
  it("turns both streams on when another file opens", async () => {
    const media = createMediaStore({
      importMedia: (path) =>
        Promise.resolve(createMediaResult(path.split("/").pop() ?? path, STEREO)),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(media, choice);

    await media.getState().importPath("/media/first.mp4");
    choice.getState().setStream("video", false);
    choice.getState().setCopyAudio(true);
    expect(choice.getState().choice).toStrictEqual(AUDIO_ONLY);

    await media.getState().importPath("/media/second.mp4");
    expect(choice.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);
    expect(choice.getState().copyAudio).toBe(false);
  });

  it("turns the copy of the audio off when the same file opens again", async () => {
    const media = createMediaStore({
      importMedia: () => Promise.resolve(createMediaResult("clip.mp4", STEREO)),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(media, choice);

    await media.getState().importPath("/media/clip.mp4");
    choice.getState().setCopyAudio(true);
    await media.getState().importPath("/media/clip.mp4");
    expect(choice.getState().copyAudio).toBe(false);
  });

  it("turns the Adjust switch off when the media changes (ADR 061)", async () => {
    const media = createMediaStore({
      importMedia: () => Promise.resolve(createMediaResult("clip.mp4", STEREO)),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(media, choice);

    await media.getState().importPath("/media/clip.mp4");
    choice.getState().setAdjustGain(true);
    await media.getState().importPath("/media/clip.mp4");
    expect(choice.getState().adjustGain).toBe(false);
  });

  it("clears the default of the Adjust switch when the media changes (ADR 080)", async () => {
    const media = createMediaStore({
      importMedia: () => Promise.resolve(createMediaResult("clip.mp4", STEREO)),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(media, choice);
    const flac: AdjustGainBasis = { presetId: "flac", byDefault: true };

    await media.getState().importPath("/media/clip.mp4");
    choice.getState().adoptAdjustGainDefault(flac);
    choice.getState().setAdjustGain(false, flac);
    await media.getState().importPath("/media/clip.mp4");
    expect(choice.getState().adjustGainBasis).toBeNull();
    // The preset gives its default again for the new media.
    expect(resolveAdjustGain(choice.getState(), flac)).toBe(true);
  });

  it("turns both streams on when the same file opens again, and when the media closes", async () => {
    const media = createMediaStore({
      importMedia: () => Promise.resolve(createMediaResult("clip.mp4", STEREO)),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(media, choice);

    await media.getState().importPath("/media/clip.mp4");
    choice.getState().setStream("audio", false);
    await media.getState().importPath("/media/clip.mp4");
    expect(choice.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);

    choice.getState().setStream("audio", false);
    media.getState().reset();
    expect(choice.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);
  });

  it("keeps the choice while the same media stays open", async () => {
    let fail = false;
    const media = createMediaStore({
      importMedia: () =>
        fail
          ? Promise.reject(new Error("unreadable"))
          : Promise.resolve(createMediaResult("clip.mp4", STEREO)),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(media, choice);

    await media.getState().importPath("/media/clip.mp4");
    choice.getState().setStream("video", false);

    // A failed import keeps the open media, and so do the loading state and the error.
    fail = true;
    await media.getState().importPath("/media/broken.mp4");
    media.getState().dismissError();
    expect(media.getState().media?.fileName).toBe("clip.mp4");
    expect(choice.getState().choice).toStrictEqual(AUDIO_ONLY);
  });

  it("stops at the function that it returns", async () => {
    const media = createMediaStore({
      importMedia: () => Promise.resolve(createMediaResult("clip.mp4", null)),
    });
    const choice = createExportStreamChoiceStore(AUDIO_ONLY);
    const unbind = bindStreamChoiceToMedia(media, choice);
    unbind();

    await media.getState().importPath("/media/clip.mp4");
    expect(choice.getState().choice).toStrictEqual(AUDIO_ONLY);
  });
});

describe("the application stores", () => {
  afterEach(() => {
    mediaStore.getState().reset();
    exportStreamChoiceStore.getState().reset();
  });

  it("bind the stream choice to the open media for the session", () => {
    mediaStore.setState({ media: createMediaResult("first.mp4", STEREO) });
    exportStreamChoiceStore.getState().setStream("audio", false);
    expect(exportStreamChoiceStore.getState().choice).toStrictEqual(VIDEO_ONLY);

    mediaStore.setState({ media: createMediaResult("second.mp4", STEREO) });
    expect(exportStreamChoiceStore.getState().choice).toStrictEqual(
      BOTH_EXPORT_STREAMS,
    );
  });
});
