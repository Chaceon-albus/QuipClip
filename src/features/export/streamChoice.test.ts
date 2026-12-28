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
  exportStreamChoiceOf,
  exportStreamChoiceStore,
  presetAdjustGainBasis,
  presetStreamsBasis,
  resolveAdjustGain,
  resolveExportStreams,
  resolveStreamChoice,
  sourceHasAudio,
  sourceHasVideo,
  type AdjustGainBasis,
  type ExportStreamChoice,
  type StreamSource,
  type StreamsBasis,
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

const WITH_AUDIO: StreamSource = { audio: STEREO };
const WITHOUT_AUDIO: StreamSource = { audio: null };
const AUDIO_SOURCE: StreamSource = { audio: STEREO, audioOnly: true };

describe("sourceHasVideo", () => {
  it("is false only for an audio source (ADR 109)", () => {
    expect(sourceHasVideo(AUDIO_SOURCE)).toBe(false);
    expect(sourceHasVideo(WITH_AUDIO)).toBe(true);
    expect(sourceHasVideo({ audio: STEREO, audioOnly: false })).toBe(true);
    expect(sourceHasVideo(null)).toBe(true);
  });
});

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
    expect(resolveExportStreams(choice, WITH_AUDIO)).toBe(streams);
    expect(resolveExportStreams(choice, null)).toBe(streams);
  });

  it.each([BOTH_EXPORT_STREAMS, VIDEO_ONLY, AUDIO_ONLY, NEITHER])(
    "gives the video only for a source with no audio, whatever the choice (%o)",
    (choice) => {
      expect(resolveExportStreams(choice, WITHOUT_AUDIO)).toBe("videoOnly");
    },
  );

  it.each([BOTH_EXPORT_STREAMS, VIDEO_ONLY, AUDIO_ONLY, NEITHER])(
    "gives the audio only for an audio source, whatever the choice (%o)",
    (choice) => {
      expect(resolveExportStreams(choice, AUDIO_SOURCE)).toBe("audioOnly");
    },
  );

  it("names a value of the wire contract for every input", () => {
    for (const choice of [BOTH_EXPORT_STREAMS, VIDEO_ONLY, AUDIO_ONLY, NEITHER]) {
      for (const source of [WITH_AUDIO, WITHOUT_AUDIO, AUDIO_SOURCE, null]) {
        expect(EXPORT_STREAMS).toContain(resolveExportStreams(choice, source));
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

describe("the default of the stream switches (ADR 087)", () => {
  const MUSIC_AUDIO: StreamsBasis = { presetId: "music", defaultStreams: "audioOnly" };
  const MUSIC_VIDEO: StreamsBasis = { presetId: "music", defaultStreams: "videoOnly" };
  const MUSIC_BOTH: StreamsBasis = {
    presetId: "music",
    defaultStreams: "videoAndAudio",
  };
  const H264_BOTH: StreamsBasis = { presetId: "h264", defaultStreams: "videoAndAudio" };
  const SILENT_VIDEO: StreamsBasis = {
    presetId: "silent",
    defaultStreams: "videoOnly",
  };

  it("reads the basis of a preset from its id and its default", () => {
    expect(
      presetStreamsBasis({ id: "music", defaultStreams: "audioOnly" }),
    ).toStrictEqual(MUSIC_AUDIO);
    expect(
      presetStreamsBasis({ id: "h264", defaultStreams: "videoAndAudio" }),
    ).toStrictEqual(H264_BOTH);
  });

  it("turns each default into the switches that resolve to it", () => {
    expect(exportStreamChoiceOf("videoAndAudio")).toStrictEqual(BOTH_EXPORT_STREAMS);
    expect(exportStreamChoiceOf("videoOnly")).toStrictEqual(VIDEO_ONLY);
    expect(exportStreamChoiceOf("audioOnly")).toStrictEqual(AUDIO_ONLY);
    for (const streams of EXPORT_STREAMS) {
      expect(resolveExportStreams(exportStreamChoiceOf(streams), null)).toBe(streams);
    }
  });

  it("resolves to the default of a preset whose default the store did not take", () => {
    // A store after a reset holds no basis, so each preset gives its own default.
    const reset = { choice: BOTH_EXPORT_STREAMS, streamsBasis: null };
    expect(resolveStreamChoice(reset, MUSIC_AUDIO)).toStrictEqual(AUDIO_ONLY);
    expect(resolveStreamChoice(reset, SILENT_VIDEO)).toStrictEqual(VIDEO_ONLY);
    expect(resolveStreamChoice(reset, H264_BOTH)).toStrictEqual(BOTH_EXPORT_STREAMS);
    // A store that took the default of another preset: the choice of that preset, also a turn
    // by the user, does not apply to the shown preset.
    expect(
      resolveStreamChoice({ choice: VIDEO_ONLY, streamsBasis: H264_BOTH }, MUSIC_AUDIO),
    ).toStrictEqual(AUDIO_ONLY);
    // Another default of the same preset.
    expect(
      resolveStreamChoice(
        { choice: BOTH_EXPORT_STREAMS, streamsBasis: MUSIC_AUDIO },
        MUSIC_VIDEO,
      ),
    ).toStrictEqual(VIDEO_ONLY);
    // An equal basis that is another object is the same basis.
    expect(
      resolveStreamChoice(
        { choice: BOTH_EXPORT_STREAMS, streamsBasis: MUSIC_AUDIO },
        { presetId: "music", defaultStreams: "audioOnly" },
      ),
    ).toStrictEqual(BOTH_EXPORT_STREAMS);
  });

  it("resolves to the choice of the store for its own basis, and with no preset", () => {
    expect(
      resolveStreamChoice(
        { choice: BOTH_EXPORT_STREAMS, streamsBasis: MUSIC_AUDIO },
        MUSIC_AUDIO,
      ),
    ).toStrictEqual(BOTH_EXPORT_STREAMS);
    expect(
      resolveStreamChoice({ choice: AUDIO_ONLY, streamsBasis: H264_BOTH }, H264_BOTH),
    ).toStrictEqual(AUDIO_ONLY);
    expect(
      resolveStreamChoice({ choice: VIDEO_ONLY, streamsBasis: null }, null),
    ).toStrictEqual(VIDEO_ONLY);
    expect(
      resolveStreamChoice({ choice: AUDIO_ONLY, streamsBasis: MUSIC_AUDIO }, null),
    ).toStrictEqual(AUDIO_ONLY);
  });

  it("resolves to the choice of the store while the save panel freezes it", () => {
    expect(
      resolveStreamChoice(
        { choice: VIDEO_ONLY, streamsBasis: H264_BOTH },
        MUSIC_AUDIO,
        true,
      ),
    ).toStrictEqual(VIDEO_ONLY);
    expect(
      resolveStreamChoice(
        { choice: BOTH_EXPORT_STREAMS, streamsBasis: null },
        MUSIC_AUDIO,
        true,
      ),
    ).toStrictEqual(BOTH_EXPORT_STREAMS);
    expect(
      resolveStreamChoice(
        { choice: VIDEO_ONLY, streamsBasis: H264_BOTH },
        MUSIC_AUDIO,
        false,
      ),
    ).toStrictEqual(AUDIO_ONLY);
  });

  it("takes the default of the first preset after a reset", () => {
    const store = createExportStreamChoiceStore();
    expect(store.getState().streamsBasis).toBeNull();
    store.getState().adoptStreamsDefault(MUSIC_AUDIO);
    expect(store.getState()).toMatchObject({
      choice: AUDIO_ONLY,
      streamsBasis: MUSIC_AUDIO,
    });
  });

  it("takes the default of a preset once, so that a turn by the user stays", () => {
    const store = createExportStreamChoiceStore();
    store.getState().adoptStreamsDefault(MUSIC_AUDIO);

    // The user turns the video on. The same default again changes nothing, also as another
    // object, as at a later opening of the dialog with the same preset.
    store
      .getState()
      .setStream("video", true, { presetId: "music", defaultStreams: "audioOnly" });
    expect(store.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);
    const listener = vi.fn();
    const unsubscribe = store.subscribe(listener);
    store
      .getState()
      .adoptStreamsDefault({ presetId: "music", defaultStreams: "audioOnly" });
    expect(store.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);
    expect(listener).not.toHaveBeenCalled();
    unsubscribe();

    // Another preset gives its default, and the first preset then gives its default again.
    store.getState().adoptStreamsDefault(SILENT_VIDEO);
    expect(store.getState()).toMatchObject({
      choice: VIDEO_ONLY,
      streamsBasis: SILENT_VIDEO,
    });
    store.getState().adoptStreamsDefault(MUSIC_AUDIO);
    expect(store.getState()).toMatchObject({
      choice: AUDIO_ONLY,
      streamsBasis: MUSIC_AUDIO,
    });

    // A changed default of the same preset is a new basis, and it discards a turn by the user.
    store.getState().setStream("video", true, MUSIC_AUDIO);
    store.getState().adoptStreamsDefault(MUSIC_BOTH);
    expect(store.getState()).toMatchObject({
      choice: BOTH_EXPORT_STREAMS,
      streamsBasis: MUSIC_BOTH,
    });
    store.getState().adoptStreamsDefault(MUSIC_VIDEO);
    expect(store.getState()).toMatchObject({
      choice: VIDEO_ONLY,
      streamsBasis: MUSIC_VIDEO,
    });
  });

  it("gives the default of another preset with the same default, and discards a turn", () => {
    // The store took the default of a video-and-audio preset, and the user turned the audio off.
    const store = createExportStreamChoiceStore();
    store.getState().adoptStreamsDefault(H264_BOTH);
    store.getState().setStream("audio", false, H264_BOTH);
    expect(store.getState()).toMatchObject({
      choice: VIDEO_ONLY,
      streamsBasis: H264_BOTH,
    });
    // The step shows another preset with the same default. The basis names another preset, so
    // the switches show its default before the store takes it.
    expect(resolveStreamChoice(store.getState(), MUSIC_BOTH)).toStrictEqual(
      BOTH_EXPORT_STREAMS,
    );
    store.getState().adoptStreamsDefault(MUSIC_BOTH);
    expect(store.getState()).toMatchObject({
      choice: BOTH_EXPORT_STREAMS,
      streamsBasis: MUSIC_BOTH,
    });
  });

  it("starts a turn before the store took the default from that default, and records the basis", () => {
    // The store holds the default of an earlier video-only preset: the video on and the audio
    // off.
    const store = createExportStreamChoiceStore(
      VIDEO_ONLY,
      false,
      false,
      null,
      SILENT_VIDEO,
    );
    // The step shows the audio-only preset, whose default the store did not take yet. Its
    // switches show the audio only, and the user turns the video on. A turn that started from
    // the choice of the store would leave the audio off.
    expect(resolveStreamChoice(store.getState(), MUSIC_AUDIO)).toStrictEqual(
      AUDIO_ONLY,
    );
    store.getState().setStream("video", true, MUSIC_AUDIO);
    expect(store.getState()).toMatchObject({
      choice: BOTH_EXPORT_STREAMS,
      streamsBasis: MUSIC_AUDIO,
    });
    // The adoption that follows keeps the turn.
    store.getState().adoptStreamsDefault(MUSIC_AUDIO);
    expect(store.getState().choice).toStrictEqual(BOTH_EXPORT_STREAMS);

    // A turn of the audio off before the store took the default of a video-and-audio preset
    // starts from both streams, and not from the choice of the store.
    const other = createExportStreamChoiceStore(
      VIDEO_ONLY,
      false,
      false,
      null,
      SILENT_VIDEO,
    );
    other.getState().setStream("audio", false, MUSIC_BOTH);
    expect(other.getState()).toMatchObject({
      choice: VIDEO_ONLY,
      streamsBasis: MUSIC_BOTH,
    });
    other.getState().setStream("video", false, MUSIC_BOTH);
    expect(other.getState().choice).toStrictEqual(VIDEO_ONLY);
    // A turn that leaves the shown switches as they are still records the basis.
    const same = createExportStreamChoiceStore(
      BOTH_EXPORT_STREAMS,
      false,
      false,
      null,
      H264_BOTH,
    );
    same.getState().setStream("video", true, SILENT_VIDEO);
    expect(same.getState()).toMatchObject({
      choice: VIDEO_ONLY,
      streamsBasis: SILENT_VIDEO,
    });
  });

  it("keeps the last stream of the shown switches on", () => {
    // The store holds both streams for another preset. The shown preset gives the audio only,
    // so a turn of the audio off would leave no stream, and it does nothing.
    const store = createExportStreamChoiceStore(
      BOTH_EXPORT_STREAMS,
      false,
      false,
      null,
      H264_BOTH,
    );
    const listener = vi.fn();
    store.subscribe(listener);
    store.getState().setStream("audio", false, MUSIC_AUDIO);
    expect(store.getState()).toMatchObject({
      choice: BOTH_EXPORT_STREAMS,
      streamsBasis: H264_BOTH,
    });
    expect(listener).not.toHaveBeenCalled();

    // After the adoption, the same rule holds for the choice of the store.
    store.getState().adoptStreamsDefault(MUSIC_AUDIO);
    store.getState().setStream("audio", false, MUSIC_AUDIO);
    expect(store.getState().choice).toStrictEqual(AUDIO_ONLY);
  });

  it("keeps the basis of a turn without one, and notifies no listener for no change", () => {
    const store = createExportStreamChoiceStore();
    store.getState().adoptStreamsDefault(H264_BOTH);
    store.getState().setStream("audio", false);
    expect(store.getState()).toMatchObject({
      choice: VIDEO_ONLY,
      streamsBasis: H264_BOTH,
    });
    const listener = vi.fn();
    store.subscribe(listener);
    store.getState().setStream("audio", false, H264_BOTH);
    store.getState().setStream("video", true, H264_BOTH);
    expect(listener).not.toHaveBeenCalled();
  });

  it("keeps the copy of the audio when it takes a default (ADR 048)", () => {
    const store = createExportStreamChoiceStore();
    store.getState().setCopyAudio(true);
    store.getState().adoptStreamsDefault(SILENT_VIDEO);
    expect(store.getState()).toMatchObject({ choice: VIDEO_ONLY, copyAudio: true });
    // The user turns the audio on again: the copy applies again where the step offers it.
    store.getState().setStream("audio", true, SILENT_VIDEO);
    expect(store.getState()).toMatchObject({
      choice: BOTH_EXPORT_STREAMS,
      copyAudio: true,
    });
  });

  it("keeps the streams basis and the Adjust basis independent", () => {
    const store = createExportStreamChoiceStore();
    const flacOn: AdjustGainBasis = { presetId: "music", byDefault: true };
    store.getState().adoptStreamsDefault(MUSIC_AUDIO);
    store.getState().adoptAdjustGainDefault(flacOn);
    store.getState().setStream("video", true, MUSIC_AUDIO);
    store.getState().setAdjustGain(false, flacOn);

    // A changed default of the Adjust switch does not change the stream switches.
    store.getState().adoptAdjustGainDefault({ presetId: "music", byDefault: false });
    expect(store.getState()).toMatchObject({
      choice: BOTH_EXPORT_STREAMS,
      streamsBasis: MUSIC_AUDIO,
    });
    // A changed default of the streams does not change the Adjust switch.
    store.getState().setAdjustGain(true, { presetId: "music", byDefault: false });
    store.getState().adoptStreamsDefault(MUSIC_VIDEO);
    expect(store.getState()).toMatchObject({
      choice: VIDEO_ONLY,
      adjustGain: true,
      adjustGainBasis: { presetId: "music", byDefault: false },
    });
  });

  it("clears the basis at a reset, so that the next preset gives its default again", () => {
    const store = createExportStreamChoiceStore();
    store.getState().adoptStreamsDefault(MUSIC_AUDIO);
    store.getState().setStream("video", true, MUSIC_AUDIO);
    store.getState().reset();
    expect(store.getState()).toMatchObject({
      choice: BOTH_EXPORT_STREAMS,
      streamsBasis: null,
    });
    expect(resolveStreamChoice(store.getState(), MUSIC_AUDIO)).toStrictEqual(
      AUDIO_ONLY,
    );
    // A store with a basis and nothing else to reset still clears the basis.
    const both = createExportStreamChoiceStore(
      BOTH_EXPORT_STREAMS,
      false,
      false,
      null,
      H264_BOTH,
    );
    both.getState().reset();
    expect(both.getState().streamsBasis).toBeNull();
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

  it("clears the default of the stream switches when the media changes (ADR 087)", async () => {
    const media = createMediaStore({
      importMedia: () => Promise.resolve(createMediaResult("clip.mp4", STEREO)),
    });
    const choice = createExportStreamChoiceStore();
    bindStreamChoiceToMedia(media, choice);
    const music: StreamsBasis = { presetId: "music", defaultStreams: "audioOnly" };

    await media.getState().importPath("/media/clip.mp4");
    choice.getState().adoptStreamsDefault(music);
    choice.getState().setStream("video", true, music);
    await media.getState().importPath("/media/clip.mp4");
    expect(choice.getState()).toMatchObject({
      choice: BOTH_EXPORT_STREAMS,
      streamsBasis: null,
    });
    // The preset gives its default again for the new media.
    expect(resolveStreamChoice(choice.getState(), music)).toStrictEqual(AUDIO_ONLY);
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
