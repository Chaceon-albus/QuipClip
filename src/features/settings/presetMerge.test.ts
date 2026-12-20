import { describe, expect, it } from "vitest";

import {
  mergePresetDraft,
  PRESET_MERGE_UNITS,
  presetMergeUnitFields,
  presetsEqual,
  presetValuesEqual,
  type PresetMergeUnit,
} from "./presetMerge";
import type { Preset } from "./types";

function createPreset(overrides: Partial<Preset> = {}): Preset {
  return {
    id: "p",
    name: "Main",
    container: "mkv",
    defaultStreams: "videoAndAudio",
    videoEncoder: "libx264",
    audioEncoder: "aac",
    audioBitrate: 320,
    audioSampleRate: "source",
    audioChannels: "source",
    audioGainTenthsDb: 0,
    adjustAudioGainByDefault: false,
    quality: { kind: "crf", value: 20 },
    resolution: "source",
    frameRate: "source",
    pixelFormat: "yuv420p",
    videoOptions: [],
    audioOptions: [],
    ...overrides,
  };
}

/**
 * For each merge unit, a value of the draft and a value of the stored preset, both different
 * from the base of `createPreset`. The nested units change a nested value only.
 */
const UNIT_CHANGES: Record<
  PresetMergeUnit,
  { draft: Partial<Preset>; stored: Partial<Preset> }
> = {
  name: { draft: { name: "Draft" }, stored: { name: "Stored" } },
  container: { draft: { container: "mp4" }, stored: { container: "mov" } },
  defaultStreams: {
    draft: { defaultStreams: "videoOnly" },
    stored: { defaultStreams: "audioOnly" },
  },
  videoEncoder: {
    draft: { videoEncoder: "libx265" },
    stored: { videoEncoder: "libsvtav1" },
  },
  audioEncoder: {
    draft: { audioEncoder: "libopus", audioBitrate: 160 },
    stored: { audioEncoder: "libmp3lame", audioBitrate: 256 },
  },
  audioSampleRate: {
    draft: { audioSampleRate: 48000 },
    stored: { audioSampleRate: 44100 },
  },
  audioChannels: {
    draft: { audioChannels: "stereo" },
    stored: { audioChannels: "mono" },
  },
  audioGainTenthsDb: {
    draft: { audioGainTenthsDb: -15 },
    stored: { audioGainTenthsDb: 30 },
  },
  adjustAudioGainByDefault: {
    draft: { adjustAudioGainByDefault: true },
    stored: { adjustAudioGainByDefault: true },
  },
  quality: {
    draft: { quality: { kind: "crf", value: 18 } },
    stored: { quality: { kind: "crf", value: 23 } },
  },
  resolution: {
    draft: { resolution: { w: 1920, h: 1080 } },
    stored: { resolution: { w: 1280, h: 720 } },
  },
  frameRate: {
    draft: { frameRate: { n: 30000, d: 1001 } },
    stored: { frameRate: { n: 25, d: 1 } },
  },
  pixelFormat: { draft: { pixelFormat: "p010le" }, stored: { pixelFormat: "nv12" } },
  videoOptions: {
    draft: { videoOptions: [{ name: "preset", value: "slow" }] },
    stored: { videoOptions: [{ name: "tune", value: "film" }] },
  },
  audioOptions: {
    draft: { audioOptions: [{ name: "profile", value: "aac_low" }] },
    stored: { audioOptions: [{ name: "cutoff", value: "18000" }] },
  },
};

/** The fields of `preset` that the merge unit `unit` holds, as a partial preset. */
function unitValue(preset: Preset, unit: PresetMergeUnit): Partial<Preset> {
  const value: Partial<Record<keyof Preset, unknown>> = {};
  for (const field of presetMergeUnitFields(unit)) {
    if (preset[field] !== undefined) {
      value[field] = preset[field];
    }
  }
  return value as Partial<Preset>;
}

describe("the merge units", () => {
  it("cover every field of a preset except id, each field in one unit", () => {
    const fields = PRESET_MERGE_UNITS.flatMap((unit) => [
      ...presetMergeUnitFields(unit),
    ]);
    expect(new Set(fields).size).toBe(fields.length);
    expect([...fields].sort()).toEqual(
      Object.keys(createPreset())
        .filter((key) => key !== "id")
        .sort(),
    );
  });

  it("put the audio encoder and the audio bitrate in one unit (ADR 023)", () => {
    expect(presetMergeUnitFields("audioEncoder")).toEqual([
      "audioEncoder",
      "audioBitrate",
    ]);
    expect(PRESET_MERGE_UNITS).not.toContain("audioBitrate");
  });

  it("has a test change for each unit", () => {
    expect(Object.keys(UNIT_CHANGES).sort()).toEqual([...PRESET_MERGE_UNITS].sort());
  });
});

describe("mergePresetDraft", () => {
  it.each(PRESET_MERGE_UNITS)(
    "takes the stored %s when the draft did not change it",
    (unit) => {
      const base = createPreset();
      const stored = createPreset(UNIT_CHANGES[unit].stored);
      const draft = createPreset({ name: unit === "name" ? "Main" : "Draft name" });

      const { preset, storedUnits } = mergePresetDraft(draft, base, stored);

      expect(unitValue(preset, unit)).toEqual(UNIT_CHANGES[unit].stored);
      expect(storedUnits).toContain(unit);
    },
  );

  it.each(PRESET_MERGE_UNITS)(
    "keeps the %s of the draft when the draft changed it and the stored preset did not",
    (unit) => {
      const base = createPreset();
      const stored = createPreset();
      const draft = createPreset(UNIT_CHANGES[unit].draft);

      const { preset, storedUnits } = mergePresetDraft(draft, base, stored);

      expect(unitValue(preset, unit)).toEqual(UNIT_CHANGES[unit].draft);
      expect(storedUnits).not.toContain(unit);
    },
  );

  it.each(PRESET_MERGE_UNITS)(
    "keeps the %s of the draft when both copies changed it",
    (unit) => {
      const base = createPreset();
      const stored = createPreset(UNIT_CHANGES[unit].stored);
      const draft = createPreset(UNIT_CHANGES[unit].draft);

      const { preset } = mergePresetDraft(draft, base, stored);

      expect(unitValue(preset, unit)).toEqual(UNIT_CHANGES[unit].draft);
    },
  );

  it("merges each unit on its own: the draft changes some, the stored preset others", () => {
    const base = createPreset();
    const draft = createPreset({
      name: "Renamed",
      quality: { kind: "crf", value: 18 },
    });
    const stored = createPreset({
      defaultStreams: "audioOnly",
      audioOptions: [{ name: "profile", value: "aac_low" }],
    });

    const { preset } = mergePresetDraft(draft, base, stored);

    expect(preset).toEqual(
      createPreset({
        name: "Renamed",
        quality: { kind: "crf", value: 18 },
        defaultStreams: "audioOnly",
        audioOptions: [{ name: "profile", value: "aac_low" }],
      }),
    );
  });

  describe("the coupled audio encoder and bitrate", () => {
    it("keeps a lossless encoder of the draft with no bitrate over a bitrate of the other copy", () => {
      const base = createPreset();
      const draft = createPreset({ audioEncoder: "flac" });
      delete draft.audioBitrate;
      const stored = createPreset({ audioBitrate: 192 });

      const { preset } = mergePresetDraft(draft, base, stored);

      expect(preset.audioEncoder).toBe("flac");
      expect("audioBitrate" in preset).toBe(false);
    });

    it("takes a lossless encoder of the other copy with no bitrate, and no bitrate key", () => {
      const base = createPreset();
      const draft = createPreset({ name: "Renamed" });
      const stored = createPreset({ audioEncoder: "flac" });
      delete stored.audioBitrate;

      const { preset } = mergePresetDraft(draft, base, stored);

      expect(preset.audioEncoder).toBe("flac");
      expect(Object.keys(preset)).not.toContain("audioBitrate");
    });

    it("keeps a bitrate change of the draft over a lossless encoder of the other copy", () => {
      const base = createPreset();
      const draft = createPreset({ audioBitrate: 192 });
      const stored = createPreset({ audioEncoder: "flac" });
      delete stored.audioBitrate;

      const { preset } = mergePresetDraft(draft, base, stored);

      expect(preset.audioEncoder).toBe("aac");
      expect(preset.audioBitrate).toBe(192);
    });

    it("counts an absent bitrate and a present one as different", () => {
      const base = createPreset();
      delete base.audioBitrate;
      const draft = createPreset({ audioBitrate: 128 });
      const stored = createPreset({ audioEncoder: "libopus" });
      delete stored.audioBitrate;

      expect(mergePresetDraft(draft, base, stored).preset.audioBitrate).toBe(128);

      const removed = createPreset();
      delete removed.audioBitrate;
      const fromRemoved = mergePresetDraft(removed, createPreset(), createPreset());
      expect("audioBitrate" in fromRemoved.preset).toBe(false);
    });

    it("never writes an undefined bitrate", () => {
      const base = createPreset();
      const draft = createPreset({ name: "Renamed" });
      const stored = createPreset({ audioEncoder: "alac", audioBitrate: undefined });

      const { preset } = mergePresetDraft(draft, base, stored);

      expect(Object.keys(preset)).not.toContain("audioBitrate");
    });
  });

  describe("nested values", () => {
    it("compares the quality by kind and value, not by object", () => {
      const base = createPreset({ quality: { kind: "crf", value: 20 } });
      const draft = createPreset({ quality: { kind: "crf", value: 20 } });
      const stored = createPreset({ quality: { kind: "cq", value: 25 } });
      expect(mergePresetDraft(draft, base, stored).preset.quality).toEqual({
        kind: "cq",
        value: 25,
      });

      const changedKind = createPreset({ quality: { kind: "bitrate", value: 8000 } });
      expect(mergePresetDraft(changedKind, base, stored).preset.quality).toEqual({
        kind: "bitrate",
        value: 8000,
      });
    });

    it("counts a value that the user cleared (NaN) as a change", () => {
      const base = createPreset();
      const draft = createPreset({ quality: { kind: "crf", value: Number.NaN } });
      const stored = createPreset({ quality: { kind: "crf", value: 23 } });

      const { preset } = mergePresetDraft(draft, base, stored);

      expect(Number.isNaN(preset.quality.value)).toBe(true);
    });

    it("compares one dimension of the resolution and one part of the frame rate", () => {
      const base = createPreset({
        resolution: { w: 1920, h: 1080 },
        frameRate: { n: 30, d: 1 },
      });
      const draft = createPreset({
        resolution: { w: 1920, h: 1088 },
        frameRate: { n: 30, d: 1 },
      });
      const stored = createPreset({
        resolution: { w: 1280, h: 720 },
        frameRate: { n: 30000, d: 1001 },
      });

      const { preset } = mergePresetDraft(draft, base, stored);

      expect(preset.resolution).toEqual({ w: 1920, h: 1088 });
      expect(preset.frameRate).toEqual({ n: 30000, d: 1001 });
    });

    it("tells 'source' apart from a size, in both directions", () => {
      const base = createPreset();
      const draft = createPreset({ resolution: { w: 1920, h: 1080 } });
      const stored = createPreset({ frameRate: { n: 25, d: 1 } });

      const { preset } = mergePresetDraft(draft, base, stored);

      expect(preset.resolution).toEqual({ w: 1920, h: 1080 });
      expect(preset.frameRate).toEqual({ n: 25, d: 1 });
    });

    it("compares the option lists by entry and by order", () => {
      const options = [
        { name: "preset", value: "slow" },
        { name: "tune", value: "film" },
      ];
      const base = createPreset({ videoOptions: options });
      const sameLists = createPreset({ videoOptions: options.map((o) => ({ ...o })) });
      const stored = createPreset({ videoOptions: [{ name: "g", value: "60" }] });
      expect(mergePresetDraft(sameLists, base, stored).preset.videoOptions).toEqual([
        { name: "g", value: "60" },
      ]);

      const reordered = createPreset({ videoOptions: [...options].reverse() });
      expect(mergePresetDraft(reordered, base, stored).preset.videoOptions).toEqual([
        { name: "tune", value: "film" },
        { name: "preset", value: "slow" },
      ]);

      const changedValue = createPreset({
        videoOptions: [options[0], { name: "tune", value: "grain" }],
      });
      expect(mergePresetDraft(changedValue, base, stored).preset.videoOptions).toEqual([
        { name: "preset", value: "slow" },
        { name: "tune", value: "grain" },
      ]);
    });
  });

  it("keeps the id of the draft", () => {
    const { preset } = mergePresetDraft(
      createPreset({ name: "Renamed" }),
      createPreset(),
      createPreset({ container: "mp4" }),
    );
    expect(preset.id).toBe("p");
  });

  it("returns a preset that shares no object with its inputs", () => {
    const base = createPreset();
    const draft = createPreset({ resolution: { w: 1920, h: 1080 } });
    const stored = createPreset({
      quality: { kind: "crf", value: 23 },
      audioOptions: [{ name: "profile", value: "aac_low" }],
    });

    const { preset } = mergePresetDraft(draft, base, stored);

    expect(preset.quality).not.toBe(stored.quality);
    expect(preset.audioOptions).not.toBe(stored.audioOptions);
    expect(preset.audioOptions[0]).not.toBe(stored.audioOptions[0]);
    expect(preset.resolution).not.toBe(draft.resolution);
  });

  it("leaves its inputs unchanged", () => {
    const base = createPreset();
    const draft = createPreset({ name: "Renamed" });
    const stored = createPreset({ audioEncoder: "flac" });
    delete stored.audioBitrate;
    const before = structuredClone({ base, draft, stored });

    mergePresetDraft(draft, base, stored);

    expect({ base, draft, stored }).toEqual(before);
  });
});

describe("presetValuesEqual", () => {
  it("compares nested values, with NaN equal to NaN", () => {
    expect(presetValuesEqual(createPreset(), createPreset())).toBe(true);
    expect(
      presetValuesEqual(
        { kind: "crf", value: Number.NaN },
        { kind: "crf", value: Number.NaN },
      ),
    ).toBe(true);
    expect(presetValuesEqual(Number.NaN, 0)).toBe(false);
    expect(presetValuesEqual("source", { w: 1, h: 1 })).toBe(false);
    expect(presetValuesEqual([], {})).toBe(false);
  });

  it("ignores the order of the keys, and counts an undefined value as an absent key", () => {
    expect(presetValuesEqual({ w: 1, h: 2 }, { h: 2, w: 1 })).toBe(true);
    expect(presetValuesEqual({ a: 1, b: undefined }, { a: 1 })).toBe(true);
    expect(presetValuesEqual({ a: 1 }, { a: 1, b: 2 })).toBe(false);
  });
});

// Rust reduces a frame rate when it reads a document (`Rational::new`), so a save of 60/2
// returns 30/1. No other field of a preset changes on its way through Rust.
describe("presetsEqual", () => {
  const rate = (n: number, d: number): Preset => createPreset({ frameRate: { n, d } });

  it("compares valid frame rates by their reduced fractions", () => {
    expect(presetsEqual(rate(60, 2), rate(30, 1))).toBe(true);
    expect(presetsEqual(rate(60000, 2002), rate(30000, 1001))).toBe(true);
    expect(presetsEqual(rate(60, 2), rate(24, 1))).toBe(false);
    expect(presetsEqual(rate(30, 1), rate(30, 2))).toBe(false);
  });

  it("compares a frame rate that the editor refuses by its fields", () => {
    expect(presetsEqual(rate(0, 1), rate(0, 2))).toBe(false);
    expect(presetsEqual(rate(30, 0), rate(60, 0))).toBe(false);
    expect(presetsEqual(rate(-60, -2), rate(30, 1))).toBe(false);
    expect(presetsEqual(rate(Number.NaN, 1), rate(Number.NaN, 1))).toBe(true);
    expect(presetsEqual(rate(30, 1), createPreset({ frameRate: "source" }))).toBe(
      false,
    );
  });

  it("compares the id and each other field by value", () => {
    expect(presetsEqual(createPreset(), createPreset())).toBe(true);
    expect(presetsEqual(createPreset(), { ...createPreset(), id: "other" })).toBe(
      false,
    );
    expect(presetsEqual(createPreset(), createPreset({ name: "Other" }))).toBe(false);
    expect(
      presetsEqual(createPreset({ resolution: { w: 1920, h: 1080 } }), {
        ...createPreset(),
        resolution: { w: 3840, h: 2160 },
      }),
    ).toBe(false);
  });

  it("lets the merge take a stored frame rate when the draft holds the base in another form", () => {
    const merged = mergePresetDraft(
      createPreset({ name: "Edited", frameRate: { n: 60, d: 2 } }),
      createPreset({ frameRate: { n: 30, d: 1 } }),
      createPreset({ frameRate: { n: 24, d: 1 } }),
    );
    expect(merged.preset.frameRate).toEqual({ n: 24, d: 1 });
    expect(merged.preset.name).toBe("Edited");
    expect(merged.storedUnits).toContain("frameRate");
  });
});
