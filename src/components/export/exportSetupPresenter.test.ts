import { describe, expect, it } from "vitest";
import { presentExportAction } from "@/components/layout/exportActionPresenter";
import {
  presentFrameRateSelect,
  presentPresetEncoderMark,
  presentPresetRowSummary,
} from "@/components/settings/presetPresenter";
import { subscribePresetTestSources } from "@/components/settings/presetTestSync";
import type { ExportStreams } from "@/features/export/types";
import type { UnlistenFn } from "@/lib/ipc";
import { createFfmpegStore } from "@/features/ffmpeg/store";
import type { FfmpegState } from "@/features/ffmpeg/types";
import {
  createPresetTestStore,
  selectPresetTestView,
  startPresetTestSync,
} from "@/features/settings/presetTestStore";
import { createSettingsStore } from "@/features/settings/store";
import { SettingsError, type Preset, type Settings } from "@/features/settings/types";
import { FRAME_RATE_CHOICES } from "@/features/settings/videoOutputChoices";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import { MILLISECONDS_TIMECODE_DISPLAY, type TimecodeDisplay } from "@/lib/timecode";
import type { Pts, Rational, Segment } from "@/types/project";
import {
  PresetTestError,
  presetTestFingerprint,
  type PresetTestEntry,
  type PresetTestResult,
} from "@/features/settings/presetTest";
import {
  SUMMARY_FILE_NAME_MAX_GRAPHEMES,
  activeSourceDurationTicks,
  decideSetupAutoTest,
  estimateExportBytes,
  formatEstimatedSize,
  formatFps,
  formatFrameRate,
  isBelowOneKilobyte,
  isExportBusy,
  isolateText,
  presentExportSummarySentence,
  presentPresetOptions,
  presentPresetSummary,
  presetOptionStreams,
  presentSetupBlocker,
  presentSetupEncoderMark,
  presentSetupPresetTest,
  presentSetupSettingsSection,
  presentSizeEstimate,
  resolveExportSetupStepState,
  resolveSetupPresetId,
  roundToSignificantDigits,
  truncateFileNameMiddle,
  type ExactBytes,
  type ExportSizeInput,
  type ExportSummaryInput,
  type PresetSummarySource,
  type PresetOptionStreams,
  type PresetSummaryView,
} from "./exportSetupPresenter";

/** Walks a dotted message key through a catalog, as i18next does. */
function lookup(catalog: unknown, key: string): unknown {
  return key.split(".").reduce<unknown>((node, part) => {
    if (node !== null && typeof node === "object" && part in node) {
      return (node as Record<string, unknown>)[part];
    }
    return undefined;
  }, catalog);
}

/** The source of an option of the preset menu, which has audio. */
const WITH_AUDIO: PresetOptionStreams["source"] = {
  audio: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
};

function createPreset(overrides: Partial<Preset> = {}): Preset {
  return {
    id: "default-preset",
    name: "Default Preset",
    container: "mp4",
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

function createSettings(presets: Preset[], activePresetId?: string): Settings {
  return {
    schemaVersion: 5,
    revision: 1,
    activePresetId,
    presets,
  };
}

describe("exportSetupPresenter", () => {
  const formatter = new Intl.NumberFormat("en");

  describe("resolveSetupPresetId", () => {
    it("returns null when settings is null or presets are empty", () => {
      expect(resolveSetupPresetId(null, "p1")).toBeNull();
      expect(resolveSetupPresetId(createSettings([]), "p1")).toBeNull();
    });

    it("returns requestedId when a preset with that id exists", () => {
      const p1 = createPreset({ id: "p1" });
      const p2 = createPreset({ id: "p2" });
      const settings = createSettings([p1, p2], "p1");

      expect(resolveSetupPresetId(settings, "p2")).toBe("p2");
    });

    it("falls back to activePresetId when requestedId is null or missing from presets", () => {
      const p1 = createPreset({ id: "p1" });
      const p2 = createPreset({ id: "p2" });
      const settings = createSettings([p1, p2], "p2");

      expect(resolveSetupPresetId(settings, null)).toBe("p2");
      expect(resolveSetupPresetId(settings, "non-existent")).toBe("p2");
    });

    it("falls back to the first preset id when activePresetId dangles or is unset", () => {
      const p1 = createPreset({ id: "p1" });
      const p2 = createPreset({ id: "p2" });
      const settingsWithDangling = createSettings([p1, p2], "dangling-id");
      const settingsWithoutActive = createSettings([p1, p2]);

      expect(resolveSetupPresetId(settingsWithDangling, null)).toBe("p1");
      expect(resolveSetupPresetId(settingsWithoutActive, null)).toBe("p1");
    });
  });

  describe("formatFps", () => {
    it("formats fractional frame rates with at most 3 decimal fraction digits", () => {
      // 30000/1001 = 29.9700299... -> 29.97
      expect(formatFps(30000, 1001, formatter)).toBe("29.97");
      // 24000/1001 = 23.9760239... -> 23.976
      expect(formatFps(24000, 1001, formatter)).toBe("23.976");
      // 60000/1001 = 59.9400599... -> 59.94
      expect(formatFps(60000, 1001, formatter)).toBe("59.94");
      // Whole numbers
      expect(formatFps(30, 1, formatter)).toBe("30");
      expect(formatFps(24, 1, formatter)).toBe("24");
      expect(formatFps(60, 1, formatter)).toBe("60");
    });
  });

  describe("formatFrameRate", () => {
    it("labels every fixed choice as the frame rate select of the preset editor does", () => {
      const editorLabels = presentFrameRateSelect(formatter)
        .options.filter(
          (option) => option.labelKey === "settings.preset.frameRateValue",
        )
        .map((option) => option.labelValues?.value);
      expect(
        FRAME_RATE_CHOICES.map((choice) => formatFrameRate(choice.rate, formatter)),
      ).toEqual(editorLabels);
    });

    it("finds a choice by the value of the fraction, not by its terms", () => {
      expect(formatFrameRate({ n: 48, d: 2 }, formatter)).toBe("24");
      expect(formatFrameRate({ n: 60000, d: 2002 }, formatter)).toBe("29.97");
    });

    it("formats any other rate with at most 3 fraction digits", () => {
      expect(formatFrameRate({ n: 2997, d: 100 }, formatter)).toBe("29.97");
      expect(formatFrameRate({ n: 15, d: 1 }, formatter)).toBe("15");
      expect(formatFrameRate({ n: 120, d: 1 }, formatter)).toBe("120");
      expect(formatFrameRate({ n: 1, d: 3 }, formatter)).toBe("0.333");
    });

    it("uses the number format of the locale", () => {
      const german = new Intl.NumberFormat("de");
      expect(formatFrameRate({ n: 30000, d: 1001 }, german)).toBe("29,97");
      expect(formatFrameRate({ n: 2997, d: 100 }, german)).toBe("29,97");
    });
  });

  describe("truncateFileNameMiddle", () => {
    it("returns a name of at most the limit unchanged", () => {
      expect(truncateFileNameMiddle("clip.mov")).toBe("clip.mov");
      const forty = `${"a".repeat(36)}.mov`;
      expect(truncateFileNameMiddle(forty)).toBe(forty);
      expect(SUMMARY_FILE_NAME_MAX_GRAPHEMES).toBe(40);
    });

    it("keeps the start and the end of the stem, and the whole extension", () => {
      expect(truncateFileNameMiddle("abcdefghijkl.mp4", 10)).toBe("abc…kl.mp4");
    });

    it("shortens a long name to the limit by default", () => {
      const name = "Recording 2026-09-23 at 10.15.32 final cut.mov";
      const result = truncateFileNameMiddle(name);
      expect(result).toBe("Recording 2026-09-…0.15.32 final cut.mov");
      expect([...result]).toHaveLength(SUMMARY_FILE_NAME_MAX_GRAPHEMES);
    });

    it("removes the white space next to the mark", () => {
      expect(truncateFileNameMiddle("ab defgh i.mp4", 10)).toBe("ab…i.mp4");
    });

    it("shortens the whole name when the extension takes more than half the limit", () => {
      expect(truncateFileNameMiddle("ab.abcdefghijkl", 10)).toBe("ab.ab…ijkl");
    });

    it("never splits a grapheme cluster", () => {
      const family = "👩‍👩‍👧‍👦";
      const name = `${family.repeat(12)}.mov`;
      expect(truncateFileNameMiddle(name, 10)).toBe(
        `${family.repeat(3)}…${family.repeat(2)}.mov`,
      );
    });

    it("counts each Chinese character as one cluster", () => {
      const result = truncateFileNameMiddle(`${"视频片段".repeat(12)}.mp4`);
      expect([...result]).toHaveLength(SUMMARY_FILE_NAME_MAX_GRAPHEMES);
      expect(result.startsWith("视频片段")).toBe(true);
      expect(result.endsWith("片段.mp4")).toBe(true);
    });
  });

  describe("presentExportSummarySentence", () => {
    const fps25: Rational = { n: 25, d: 1 };
    const ms: Rational = { n: 1, d: 1000 };
    const framesDisplay: TimecodeDisplay = {
      format: "frames",
      rate: fps25,
      videoTimeBase: ms,
    };

    function summaryInput(
      overrides: Partial<ExportSummaryInput> = {},
    ): ExportSummaryInput {
      return {
        fileName: "clip.mov",
        segmentCount: 3,
        // 251 frames at 25 fps.
        segmentTotal: 251n,
        display: framesDisplay,
        ...overrides,
      };
    }

    it("names the count, the file, and the frame total", () => {
      expect(presentExportSummarySentence(summaryInput())).toEqual({
        key: "export.setup.summary",
        count: 3,
        fileName: "\u2068clip.mov\u2069",
        fullFileName: "\u2068clip.mov\u2069",
        shortened: false,
        title: "clip.mov",
        duration: "00:00:10:01",
      });
    });

    it("isolates the file name, so a right-to-left name cannot reorder the sentence", () => {
      const hebrew = "סרטון חופשה.mov";
      const view = presentExportSummarySentence(summaryInput({ fileName: hebrew }));
      expect(view?.fileName).toBe(`\u2068${hebrew}\u2069`);
      expect(view?.fullFileName).toBe(`\u2068${hebrew}\u2069`);
      // The tooltip shows the name alone, so it needs no isolation marks.
      expect(view?.title).toBe(hebrew);

      // Each placeholder of the catalog then holds one isolated run: the name cannot swap
      // places with the count or the duration.
      const sentence = en.export.setup.summary_other
        .replace("{{count}}", "3")
        .replace("{{fileName}}", view?.fileName ?? "")
        .replace("{{duration}}", view?.duration ?? "");
      expect(sentence).toBe(
        `Export 3 segments from \u2068${hebrew}\u2069 · 00:00:10:01 in total`,
      );
      expect(isolateText("")).toBe("\u2068\u2069");
    });

    it("shortens inside the isolation marks, which the limit does not count", () => {
      const name = `${"a".repeat(36)}.mov`;
      const view = presentExportSummarySentence(summaryInput({ fileName: name }));
      expect(view?.fileName).toBe(`\u2068${name}\u2069`);
      expect(view?.shortened).toBe(false);
    });

    it("shows the duration of the Export tooltip in each timecode format", () => {
      const cases: Partial<ExportSummaryInput>[] = [
        {},
        { segmentTotal: 10_040n, display: MILLISECONDS_TIMECODE_DISPLAY },
        { segmentTotal: null },
        { segmentTotal: null, display: MILLISECONDS_TIMECODE_DISPLAY },
        {
          segmentTotal: 1_000n,
          display: { format: "frames", rate: { n: 30000, d: 1001 }, videoTimeBase: ms },
        },
      ];
      for (const overrides of cases) {
        const input = summaryInput(overrides);
        const tooltip = presentExportAction({
          hasMedia: true,
          exportStatus: "idle",
          exportTracking: false,
          segmentCount: input.segmentCount,
          segmentTotal: input.segmentTotal,
          display: input.display,
        });
        expect(tooltip.label.key).toBe("titleBar.exportTooltip.exportSegments");
        const tooltipDuration =
          tooltip.label.key === "titleBar.exportTooltip.exportSegments"
            ? tooltip.label.duration
            : null;
        expect(presentExportSummarySentence(input)?.duration).toBe(tooltipDuration);
      }
      expect(
        presentExportSummarySentence(
          summaryInput({
            segmentTotal: 10_040n,
            display: MILLISECONDS_TIMECODE_DISPLAY,
          }),
        )?.duration,
      ).toBe("00:00:10.040");
      expect(
        presentExportSummarySentence(summaryInput({ segmentTotal: null }))?.duration,
      ).toBe("--:--:--:--");
    });

    it("shortens a long file name and keeps the whole name for the tooltip and assistive technology", () => {
      const name = "Recording 2026-09-23 at 10.15.32 final cut.mov";
      expect(presentExportSummarySentence(summaryInput({ fileName: name }))).toEqual(
        expect.objectContaining({
          fileName: "\u2068Recording 2026-09-…0.15.32 final cut.mov\u2069",
          fullFileName: `\u2068${name}\u2069`,
          shortened: true,
          title: name,
        }),
      );
    });

    it("states nothing with no open source or no segment", () => {
      expect(presentExportSummarySentence(summaryInput({ fileName: null }))).toBeNull();
      expect(
        presentExportSummarySentence(summaryInput({ segmentCount: 0 })),
      ).toBeNull();
    });
  });

  describe("presentPresetSummary", () => {
    function createSource(
      overrides: Partial<PresetSummarySource> = {},
    ): PresetSummarySource {
      return {
        width: 1920,
        height: 1080,
        avgFrameRate: { n: 30000, d: 1001 },
        rFrameRate: { n: 30000, d: 1001 },
        audio: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
        ...overrides,
      };
    }

    function rowOf(summary: PresetSummaryView, id: string) {
      return summary.groups.flatMap((group) => group.rows).find((row) => row.id === id);
    }

    it("shows an odd preset side one pixel smaller, as the plan writes it", () => {
      const preset = createPreset({ resolution: { w: 1281, h: 721 } });

      expect(
        rowOf(presentPresetSummary(preset, formatter, null), "resolution"),
      ).toEqual({
        id: "resolution",
        labelKey: "settings.preset.resolutionLabel",
        valueKey: "export.setup.resolutionValue",
        valueValues: { width: "1280", height: "720" },
      });
    });

    it("puts the container first, then the Video group and the Audio group", () => {
      const preset = createPreset({
        container: "mp4",
        videoEncoder: "libx264",
        quality: { kind: "crf", value: 22 },
        audioEncoder: "aac",
        audioBitrate: 256,
        audioSampleRate: 48000,
        audioChannels: "stereo",
        audioGainTenthsDb: 0,
        resolution: { w: 1920, h: 1080 },
        frameRate: { n: 30000, d: 1001 },
      });

      const summary = presentPresetSummary(preset, formatter, null);

      expect(summary.container).toEqual({
        id: "container",
        labelKey: "settings.preset.containerLabel",
        valueKey: "export.setup.value",
        valueValues: { value: "MP4" },
      });
      expect(summary.groups).toEqual([
        {
          id: "video",
          headingKey: "settings.preset.groupVideo",
          rows: [
            {
              id: "videoEncoder",
              labelKey: "settings.preset.videoEncoderLabel",
              valueKey: "export.setup.value",
              valueValues: { value: "libx264" },
            },
            {
              id: "quality",
              labelKey: "export.setup.qualityLabel",
              valueKey: "export.setup.qualityCrf",
              valueValues: { value: "22" },
            },
            {
              id: "pixelFormat",
              labelKey: "settings.preset.pixelFormatLabel",
              valueKey: "export.setup.value",
              valueValues: { value: "yuv420p" },
            },
            {
              id: "resolution",
              labelKey: "settings.preset.resolutionLabel",
              valueKey: "export.setup.resolutionValue",
              valueValues: { width: "1920", height: "1080" },
            },
            {
              id: "frameRate",
              labelKey: "settings.preset.frameRateLabel",
              valueKey: "export.setup.frameRateValue",
              valueValues: { value: "29.97" },
            },
          ],
        },
        {
          id: "audio",
          headingKey: "settings.preset.groupAudio",
          rows: [
            {
              id: "audioEncoder",
              labelKey: "settings.preset.audioEncoderLabel",
              valueKey: "export.setup.value",
              valueValues: { value: "aac" },
            },
            {
              id: "audioBitrate",
              labelKey: "settings.preset.audioBitrateLabel",
              valueKey: "settings.preset.audioBitrateValue",
              valueValues: { value: "256" },
            },
            {
              id: "audioSampleRate",
              labelKey: "settings.preset.audioSampleRateLabel",
              valueKey: "settings.preset.audioSampleRateValue",
              valueValues: { value: "48" },
            },
            {
              id: "audioChannels",
              labelKey: "settings.preset.audioChannelsLabel",
              valueKey: "settings.preset.audioChannelsStereo",
            },
            {
              id: "audioGain",
              labelKey: "settings.preset.audioGainLabel",
              valueKey: "export.setup.audioGainValue",
              valueValues: { value: "0.0" },
            },
          ],
        },
      ]);
    });

    it("shows the gain with its sign and one decimal place, and 0 as 0.0 (ADR 061)", () => {
      for (const [gain, value] of [
        [0, "0.0"],
        [-10, "-1.0"],
        [-15, "-1.5"],
        [5, "+0.5"],
        [-200, "-20.0"],
      ] as const) {
        const summary = presentPresetSummary(
          createPreset({ audioGainTenthsDb: gain }),
          formatter,
          null,
        );
        expect(rowOf(summary, "audioGain"), String(gain)).toEqual({
          id: "audioGain",
          labelKey: "settings.preset.audioGainLabel",
          valueKey: "export.setup.audioGainValue",
          valueValues: { value },
        });
      }
    });

    it("shows no gain row for a copy of the audio, which applies no gain", () => {
      const summary = presentPresetSummary(
        createPreset({ audioGainTenthsDb: -10 }),
        formatter,
        createSource(),
        "copy",
      );
      expect(rowOf(summary, "audioGain")).toBeUndefined();
    });

    it.each([
      ["en", "Gain", "-1.0 dB"],
      ["zh-CN", "增益", "-1.0 dB"],
    ] as const)("words the gain row in %s", (language, label, value) => {
      const catalog = language === "en" ? en : zhCN;
      expect(lookup(catalog, "settings.preset.audioGainLabel")).toBe(label);
      // The text "No Change" is gone: the row always shows a number (ADR 061).
      expect(lookup(catalog, "export.setup.audioGainNone")).toBeUndefined();
      expect(lookup(catalog, "export.setup.audioGainValue")).toBe("{{value}} dB");
      expect(
        (lookup(catalog, "export.setup.audioGainValue") as string).replace(
          "{{value}}",
          "-1.0",
        ),
      ).toBe(value);
    });

    it("shows a stated value the same way with or without an open source", () => {
      const preset = createPreset({
        audioSampleRate: 44100,
        audioChannels: "mono",
        resolution: { w: 1280, h: 720 },
        frameRate: { n: 25, d: 1 },
      });
      expect(presentPresetSummary(preset, formatter, createSource())).toEqual(
        presentPresetSummary(preset, formatter, null),
      );
    });

    it("handles the constant quality kind", () => {
      const preset = createPreset({ quality: { kind: "cq", value: 25 } });
      expect(rowOf(presentPresetSummary(preset, formatter, null), "quality")).toEqual({
        id: "quality",
        labelKey: "export.setup.qualityLabel",
        valueKey: "export.setup.qualityCq",
        valueValues: { value: "25" },
      });
    });

    it("handles quality kinds bitrate and qualityScale", () => {
      const bitratePreset = createPreset({
        quality: { kind: "bitrate", value: 8000 },
      });
      const scalePreset = createPreset({
        quality: { kind: "qualityScale", value: 50 },
      });

      expect(
        rowOf(presentPresetSummary(bitratePreset, formatter, null), "quality"),
      ).toEqual({
        id: "quality",
        labelKey: "export.setup.qualityLabel",
        valueKey: "export.setup.qualityBitrate",
        valueValues: { value: "8,000" },
      });
      expect(
        rowOf(presentPresetSummary(scalePreset, formatter, null), "quality"),
      ).toEqual({
        id: "quality",
        labelKey: "export.setup.qualityLabel",
        valueKey: "export.setup.qualityScale",
        valueValues: { value: "50" },
      });
    });

    it("handles lossless audio encoder and absent bitrate", () => {
      const losslessPreset = createPreset({
        audioEncoder: "flac",
        audioBitrate: undefined,
      });
      const defaultBitratePreset = createPreset({
        audioEncoder: "aac",
        audioBitrate: undefined,
      });

      expect(
        rowOf(presentPresetSummary(losslessPreset, formatter, null), "audioBitrate"),
      ).toEqual({
        id: "audioBitrate",
        labelKey: "settings.preset.audioBitrateLabel",
        valueKey: "export.setup.audioBitrateLossless",
      });
      expect(
        rowOf(
          presentPresetSummary(defaultBitratePreset, formatter, null),
          "audioBitrate",
        ),
      ).toEqual({
        id: "audioBitrate",
        labelKey: "settings.preset.audioBitrateLabel",
        valueKey: "settings.preset.audioBitrateDefault",
      });
    });

    it("names the value of the open source beside each 'Same as Source'", () => {
      const summary = presentPresetSummary(createPreset(), formatter, createSource());

      expect(rowOf(summary, "resolution")).toEqual({
        id: "resolution",
        labelKey: "settings.preset.resolutionLabel",
        valueKey: "export.setup.sourceResolution",
        valueValues: { width: "1920", height: "1080" },
      });
      expect(rowOf(summary, "frameRate")).toEqual({
        id: "frameRate",
        labelKey: "settings.preset.frameRateLabel",
        valueKey: "export.setup.sourceFrameRate",
        valueValues: { value: "29.97" },
      });
      expect(rowOf(summary, "audioSampleRate")).toEqual({
        id: "audioSampleRate",
        labelKey: "settings.preset.audioSampleRateLabel",
        valueKey: "export.setup.sourceSampleRate",
        valueValues: { value: "48" },
      });
      expect(rowOf(summary, "audioChannels")).toEqual({
        id: "audioChannels",
        labelKey: "settings.preset.audioChannelsLabel",
        valueKey: "export.setup.sourceChannels",
        valueValues: { count: 2 },
      });
    });

    it("keeps the frame size in plain digits and formats the rates for the locale", () => {
      const german = new Intl.NumberFormat("de");
      const summary = presentPresetSummary(
        createPreset(),
        german,
        createSource({
          width: 3840,
          height: 2160,
          audio: { index: 1, codec: "aac", sampleRate: 44100, channels: 6 },
        }),
      );
      expect(rowOf(summary, "resolution")?.valueValues).toEqual({
        width: "3840",
        height: "2160",
      });
      expect(rowOf(summary, "frameRate")?.valueValues).toEqual({ value: "29,97" });
      expect(rowOf(summary, "audioSampleRate")?.valueValues).toEqual({ value: "44,1" });
      expect(rowOf(summary, "audioChannels")?.valueValues).toEqual({ count: 6 });
    });

    it("takes the source frame rate that the export uses: avg_frame_rate, then r_frame_rate", () => {
      const fromReal = presentPresetSummary(
        createPreset(),
        formatter,
        createSource({ avgFrameRate: null, rFrameRate: { n: 25, d: 1 } }),
      );
      expect(rowOf(fromReal, "frameRate")?.valueValues).toEqual({ value: "25" });

      const fromAverage = presentPresetSummary(
        createPreset(),
        formatter,
        createSource({
          avgFrameRate: { n: 24000, d: 1001 },
          rFrameRate: { n: 24, d: 1 },
        }),
      );
      expect(rowOf(fromAverage, "frameRate")?.valueValues).toEqual({ value: "23.976" });
    });

    it("shows only 'Same as Source' for a value that the probe does not state", () => {
      const summary = presentPresetSummary(
        createPreset(),
        formatter,
        createSource({
          avgFrameRate: null,
          rFrameRate: { n: 0, d: 1 },
          audio: { index: 1, codec: null, sampleRate: null, channels: null },
        }),
      );
      for (const id of ["frameRate", "audioSampleRate", "audioChannels"]) {
        expect(rowOf(summary, id)?.valueKey).toBe("settings.preset.sourceOption");
        expect(rowOf(summary, id)?.valueValues).toBeUndefined();
      }
      expect(rowOf(summary, "resolution")?.valueKey).toBe(
        "export.setup.sourceResolution",
      );
    });

    it("shows only 'Same as Source' with no open source", () => {
      const summary = presentPresetSummary(createPreset(), formatter, null);
      for (const id of [
        "resolution",
        "frameRate",
        "audioSampleRate",
        "audioChannels",
      ]) {
        expect(rowOf(summary, id)).toEqual(
          expect.objectContaining({ valueKey: "settings.preset.sourceOption" }),
        );
        expect(rowOf(summary, id)?.valueValues).toBeUndefined();
      }
    });

    it("shows a note in place of the audio rows when the source has no audio", () => {
      const summary = presentPresetSummary(
        createPreset(),
        formatter,
        createSource({ audio: null }),
      );
      expect(summary.groups[1]).toEqual({
        id: "audio",
        headingKey: "settings.preset.groupAudio",
        rows: [],
        noteKey: "export.setup.noSourceAudio",
      });
      expect(summary.groups[0].rows).toHaveLength(5);
    });

    it("names the pixel format and the extra parameters of each stream, in command order", () => {
      const preset = createPreset({
        pixelFormat: "p010le",
        videoOptions: [
          { name: "profile", value: "main10" },
          { name: "tag", value: "hvc1" },
        ],
        audioOptions: [{ name: "aac_coder", value: "twoloop" }],
      });
      const summary = presentPresetSummary(preset, formatter, null);
      expect(rowOf(summary, "pixelFormat")).toEqual({
        id: "pixelFormat",
        labelKey: "settings.preset.pixelFormatLabel",
        valueKey: "export.setup.value",
        valueValues: { value: "p010le" },
      });
      expect(summary.groups[0].rows.map((row) => row.id)).toEqual([
        "videoEncoder",
        "quality",
        "pixelFormat",
        "resolution",
        "frameRate",
        "videoOptions",
      ]);
      expect(rowOf(summary, "videoOptions")).toEqual({
        id: "videoOptions",
        labelKey: "settings.preset.optionsLabel",
        valueKey: "export.setup.value",
        valueValues: { value: "-profile main10 -tag hvc1" },
      });
      expect(summary.groups[1].rows.map((row) => row.id)).toEqual([
        "audioEncoder",
        "audioBitrate",
        "audioSampleRate",
        "audioChannels",
        "audioGain",
        "audioOptions",
      ]);
      expect(rowOf(summary, "audioOptions")?.valueValues).toEqual({
        value: "-aac_coder twoloop",
      });
    });

    it("shows no extra parameter row for a stream without options", () => {
      const summary = presentPresetSummary(createPreset(), formatter, null);
      expect(rowOf(summary, "videoOptions")).toBeUndefined();
      expect(rowOf(summary, "audioOptions")).toBeUndefined();
    });

    it("formats 44.1 kHz sample rate correctly", () => {
      const preset = createPreset({ audioSampleRate: 44100 });
      expect(
        rowOf(presentPresetSummary(preset, formatter, null), "audioSampleRate"),
      ).toEqual({
        id: "audioSampleRate",
        labelKey: "settings.preset.audioSampleRateLabel",
        valueKey: "settings.preset.audioSampleRateValue",
        valueValues: { value: "44.1" },
      });
    });

    it("handles mono channel option", () => {
      const preset = createPreset({ audioChannels: "mono" });
      expect(
        rowOf(presentPresetSummary(preset, formatter, createSource()), "audioChannels"),
      ).toEqual({
        id: "audioChannels",
        labelKey: "settings.preset.audioChannelsLabel",
        valueKey: "settings.preset.audioChannelsMono",
      });
    });
  });

  describe("activeSourceDurationTicks", () => {
    function segment(
      id: string,
      sourceId: string,
      inPts: bigint,
      outPts: bigint,
    ): Segment {
      return {
        id,
        sourceId,
        inPts: String(inPts) as Pts,
        outPts: String(outPts) as Pts,
      };
    }

    it("adds the tick lengths of the segments of the active source only", () => {
      const segments = [
        segment("a", "s1", 90_000n, 990_900n),
        segment("b", "s2", 0n, 5_000_000n),
        segment("c", "s1", 2_000_000n, 2_900_900n),
      ];
      expect(activeSourceDurationTicks(segments, "s1")).toBe(1_801_800n);
      expect(activeSourceDurationTicks(segments, "s2")).toBe(5_000_000n);
    });

    it("counts from any start PTS, a negative one too", () => {
      expect(
        activeSourceDurationTicks([segment("a", "s1", -3_003n, 3_003n)], "s1"),
      ).toBe(6_006n);
    });

    it("keeps the sum exact beyond the safe integer range", () => {
      const big = 2n ** 61n;
      expect(
        activeSourceDurationTicks(
          [segment("a", "s1", 0n, big), segment("b", "s1", big, 2n * big)],
          "s1",
        ),
      ).toBe(2n * big);
    });

    it("returns 0 with no segment of the active source, or no active source", () => {
      const segments = [segment("a", "s1", 0n, 10n)];
      expect(activeSourceDurationTicks([], "s1")).toBe(0n);
      expect(activeSourceDurationTicks(segments, "s2")).toBe(0n);
      expect(activeSourceDurationTicks(segments, null)).toBe(0n);
    });

    it("returns null for a segment of the active source with no valid range", () => {
      const valid = segment("a", "s1", 0n, 10n);
      expect(
        activeSourceDurationTicks([valid, segment("b", "s1", 20n, 20n)], "s1"),
      ).toBe(null);
      expect(
        activeSourceDurationTicks([valid, segment("b", "s1", 30n, 20n)], "s1"),
      ).toBe(null);
      expect(
        activeSourceDurationTicks(
          [valid, { id: "b", sourceId: "s1", inPts: "01" as Pts, outPts: "20" as Pts }],
          "s1",
        ),
      ).toBeNull();
      // A broken segment of another source does not hide the duration of this one.
      expect(
        activeSourceDurationTicks([valid, segment("b", "s2", 30n, 20n)], "s1"),
      ).toBe(10n);
    });

    it("gives the estimate from the segments, in ticks and not in the frames of the display", () => {
      // Two segments of 300 frames at 30000/1001 fps in a 1/90000 time base: 3003 ticks per
      // frame, 900,900 ticks per segment, 20.02 s in total. The frame display counts 600.
      const segments = [
        segment("a", "s1", 90_000n, 990_900n),
        segment("b", "s2", 0n, 5_000_000n),
        segment("c", "s1", 2_000_000n, 2_900_900n),
      ];
      const videoTimeBase: Rational = { n: 1, d: 90000 };
      const input: ExportSizeInput = {
        preset: {
          quality: { kind: "bitrate", value: 8000 },
          audioEncoder: "aac",
          audioBitrate: 320,
        },
        streams: "videoAndAudio",
        durationTicks: activeSourceDurationTicks(segments, "s1"),
        videoTimeBase,
      };
      const bytes = estimateExportBytes(input);
      // 8320 kbps × 1000 / 8 × 20.02 s = 20,820,800 bytes.
      expect(bytes).not.toBeNull();
      expect(bytes!.num).toBe(20_820_800n * bytes!.den);
      expect(presentSizeEstimate(input, formatter)).toEqual({
        key: "export.setup.estimatedSize",
        values: { size: "21 MB" },
      });
    });
  });

  describe("estimateExportBytes", () => {
    const ms: Rational = { n: 1, d: 1000 };

    function sizeInput(overrides: Partial<ExportSizeInput> = {}): ExportSizeInput {
      return {
        preset: {
          quality: { kind: "bitrate", value: 8000 },
          audioEncoder: "aac",
          audioBitrate: 320,
        },
        streams: "videoAndAudio",
        // 10 s.
        durationTicks: 10_000n,
        videoTimeBase: ms,
        ...overrides,
      };
    }

    /** The exact value of an estimate, which must be a whole number of bytes here. */
    function wholeBytes(bytes: ExactBytes | null): bigint | null {
      if (bytes === null) {
        return null;
      }
      expect(bytes.num % bytes.den).toBe(0n);
      return bytes.num / bytes.den;
    }

    it("multiplies the video and the audio bitrate by the duration", () => {
      // (8000 + 320) kbps × 1000 / 8 × 10 s
      expect(wholeBytes(estimateExportBytes(sizeInput()))).toBe(10_400_000n);
    });

    it("adds no audio when the export writes no audio stream", () => {
      expect(wholeBytes(estimateExportBytes(sizeInput({ streams: "videoOnly" })))).toBe(
        10_000_000n,
      );
      // With no audio stream, the audio settings of the preset do not matter.
      expect(
        wholeBytes(
          estimateExportBytes(
            sizeInput({
              streams: "videoOnly",
              preset: {
                quality: { kind: "bitrate", value: 8000 },
                audioEncoder: "flac",
              },
            }),
          ),
        ),
      ).toBe(10_000_000n);
    });

    it("keeps the duration exact in a time base that is not a whole fraction of a second", () => {
      // 1001 frames at 30000/1001 fps in a 1/90000 time base: 3003 ticks each, 33.4 s.
      const bytes = estimateExportBytes(
        sizeInput({
          preset: {
            quality: { kind: "bitrate", value: 1 },
            audioEncoder: "aac",
            audioBitrate: 1,
          },
          durationTicks: 1001n * 3003n,
          videoTimeBase: { n: 1, d: 90000 },
        }),
      );
      // 2 kbps × 1000 / 8 × 3006003 / 90000 s = 8350.00833... bytes, as an exact fraction.
      expect(bytes).not.toBeNull();
      expect(bytes!.num * 90000n * 8n).toBe(2000n * 3006003n * bytes!.den);
    });

    it("stays exact beyond the safe integer range", () => {
      const ticks = 2n ** 60n;
      const bytes = estimateExportBytes(sizeInput({ durationTicks: ticks }));
      expect(bytes).not.toBeNull();
      expect(bytes!.num * 8n * 1000n).toBe(8320n * 1000n * ticks * bytes!.den);
    });

    it("gives no estimate for a CRF or a quality scale", () => {
      for (const kind of ["crf", "qualityScale"] as const) {
        expect(
          estimateExportBytes(
            sizeInput({
              preset: {
                quality: { kind, value: 20 },
                audioEncoder: "aac",
                audioBitrate: 320,
              },
            }),
          ),
        ).toBeNull();
      }
    });

    it("gives no estimate when the audio bitrate of a source with audio is not known", () => {
      expect(
        estimateExportBytes(
          sizeInput({
            preset: { quality: { kind: "bitrate", value: 8000 }, audioEncoder: "aac" },
          }),
        ),
      ).toBeNull();
      for (const audioEncoder of ["flac", "alac"]) {
        expect(
          estimateExportBytes(
            sizeInput({
              preset: {
                quality: { kind: "bitrate", value: 8000 },
                audioEncoder,
                audioBitrate: 320,
              },
            }),
          ),
        ).toBeNull();
      }
    });

    it("gives no estimate for a bitrate of 0 kbps", () => {
      expect(
        estimateExportBytes(
          sizeInput({
            preset: {
              quality: { kind: "bitrate", value: 0 },
              audioEncoder: "aac",
              audioBitrate: 320,
            },
          }),
        ),
      ).toBeNull();
      expect(
        estimateExportBytes(
          sizeInput({
            preset: {
              quality: { kind: "bitrate", value: 8000 },
              audioEncoder: "aac",
              audioBitrate: 0,
            },
          }),
        ),
      ).toBeNull();
    });

    it("gives no estimate when the duration or the time base is not known", () => {
      expect(estimateExportBytes(sizeInput({ durationTicks: null }))).toBeNull();
      expect(estimateExportBytes(sizeInput({ durationTicks: 0n }))).toBeNull();
      expect(estimateExportBytes(sizeInput({ durationTicks: -1n }))).toBeNull();
      expect(estimateExportBytes(sizeInput({ videoTimeBase: null }))).toBeNull();
      expect(
        estimateExportBytes(sizeInput({ videoTimeBase: { n: 0, d: 1 } })),
      ).toBeNull();
    });

    describe("the streams that the export writes (ADR 036)", () => {
      it("counts each stream that the export writes, and only those", () => {
        // 10 s at 8000 kbps of video and 320 kbps of audio.
        expect(wholeBytes(estimateExportBytes(sizeInput()))).toBe(10_400_000n);
        expect(
          wholeBytes(estimateExportBytes(sizeInput({ streams: "videoOnly" }))),
        ).toBe(10_000_000n);
        expect(
          wholeBytes(estimateExportBytes(sizeInput({ streams: "audioOnly" }))),
        ).toBe(400_000n);
      });

      it("estimates an audio-only export whatever the video quality", () => {
        for (const quality of [
          { kind: "crf", value: 20 },
          { kind: "qualityScale", value: 5 },
          { kind: "bitrate", value: 0 },
        ] as const) {
          const input = sizeInput({
            streams: "audioOnly",
            preset: { quality, audioEncoder: "aac", audioBitrate: 320 },
          });
          expect(wholeBytes(estimateExportBytes(input))).toBe(400_000n);
          expect(presentSizeEstimate(input, formatter)).toEqual({
            key: "export.setup.estimatedSize",
            values: { size: "400 kB" },
          });
        }
      });

      it("needs the video bitrate whenever the export writes video", () => {
        const crf = {
          quality: { kind: "crf", value: 20 },
          audioEncoder: "aac",
          audioBitrate: 320,
        } as const;
        for (const streams of ["videoAndAudio", "videoOnly"] as const) {
          expect(estimateExportBytes(sizeInput({ streams, preset: crf }))).toBeNull();
        }
      });

      it("needs the audio bitrate whenever the export writes audio", () => {
        for (const preset of [
          { quality: { kind: "bitrate", value: 8000 }, audioEncoder: "flac" },
          { quality: { kind: "bitrate", value: 8000 }, audioEncoder: "aac" },
        ] as const) {
          expect(
            estimateExportBytes(sizeInput({ streams: "audioOnly", preset })),
          ).toBeNull();
          expect(
            estimateExportBytes(sizeInput({ streams: "videoAndAudio", preset })),
          ).toBeNull();
          // A video-only export ignores the audio settings.
          expect(
            wholeBytes(
              estimateExportBytes(sizeInput({ streams: "videoOnly", preset })),
            ),
          ).toBe(10_000_000n);
        }
      });
    });
  });

  describe("roundToSignificantDigits", () => {
    it.each([
      [10_400_000n, 1n, 10n, 6],
      [125n, 1n, 13n, 1],
      [124n, 1n, 12n, 1],
      [1n, 8n, 13n, -2],
      [1n, 3n, 33n, -2],
      [5n, 1n, 50n, -1],
      [99n, 10n, 99n, -1],
      [100n, 10n, 10n, 0],
      [996n, 100n, 10n, 0],
      [999_600_000n, 1n, 10n, 8],
    ])("rounds %s / %s to %s × 10^%s", (num, den, mantissa, exponent) => {
      expect(roundToSignificantDigits(num, den, 2)).toEqual({ mantissa, exponent });
    });

    it("rounds to any count of digits", () => {
      expect(roundToSignificantDigits(123_456n, 1n, 1)).toEqual({
        mantissa: 1n,
        exponent: 5,
      });
      expect(roundToSignificantDigits(123_456n, 1n, 4)).toEqual({
        mantissa: 1235n,
        exponent: 2,
      });
    });

    it("returns null for a value that is not positive or a count below 1", () => {
      expect(roundToSignificantDigits(0n, 1n, 2)).toBeNull();
      expect(roundToSignificantDigits(-5n, 1n, 2)).toBeNull();
      expect(roundToSignificantDigits(5n, 0n, 2)).toBeNull();
      expect(roundToSignificantDigits(5n, 1n, 0)).toBeNull();
    });
  });

  describe("formatEstimatedSize", () => {
    const bytes = (num: bigint, den = 1n): ExactBytes => ({ num, den });

    it.each([
      [10_400_000n, "10 MB"],
      [125_000_000n, "130 MB"],
      [994_000_000n, "990 MB"],
      // The rounding boundary between MB and GB: 99.5 × 10^7 rounds up to 1.0 × 10^9.
      [994_999_999n, "990 MB"],
      [995_000_000n, "1 GB"],
      [999_600_000n, "1 GB"],
      [1_000n, "1 kB"],
      [1_234_567_890n, "1.2 GB"],
      [130_000n, "130 kB"],
      [999_000n, "1 MB"],
      [1_500_000_000_000n, "1.5 TB"],
      [2_500_000_000_000_000n, "2,500 TB"],
    ])("formats %s bytes as %s", (value, text) => {
      expect(formatEstimatedSize(bytes(value), "en")).toBe(text);
    });

    it("formats no value below 1 kB, which has a message of its own", () => {
      expect(formatEstimatedSize(bytes(125n), "en")).toBeNull();
      expect(formatEstimatedSize(bytes(999n), "en")).toBeNull();
      // 999.6 bytes would round to 1.0 kB, but the value is below 1 kB.
      expect(formatEstimatedSize(bytes(9_996n, 10n), "en")).toBeNull();
    });

    it("compares a value with 1 kB exactly", () => {
      expect(isBelowOneKilobyte(bytes(999n))).toBe(true);
      expect(isBelowOneKilobyte(bytes(9_999n, 10n))).toBe(true);
      expect(isBelowOneKilobyte(bytes(1_000n))).toBe(false);
      expect(isBelowOneKilobyte(bytes(8_000n, 8n))).toBe(false);
    });

    it("uses the number format of the locale", () => {
      expect(formatEstimatedSize(bytes(1_234_567_890n), "zh-CN")).toBe("1.2 GB");
      // German puts a no-break space between the number and the unit.
      expect(formatEstimatedSize(bytes(1_234_567_890n), "de")).toBe("1,2 GB");
    });

    it("returns null for a value that is not positive", () => {
      expect(formatEstimatedSize(bytes(0n), "en")).toBeNull();
    });
  });

  describe("presentSizeEstimate", () => {
    const input: ExportSizeInput = {
      preset: {
        quality: { kind: "bitrate", value: 12_000 },
        audioEncoder: "aac",
        audioBitrate: 320,
      },
      streams: "videoAndAudio",
      // 83.48 s.
      durationTicks: 83_480n,
      videoTimeBase: { n: 1, d: 1000 },
    };

    it("gives the rounded size for a preset in bitrate mode", () => {
      // 12320 kbps × 1000 / 8 × 83.48 s = 128,559,200 bytes.
      expect(presentSizeEstimate(input, formatter)).toEqual({
        key: "export.setup.estimatedSize",
        values: { size: "130 MB" },
      });
    });

    it("says 'less than 1 kB' for an estimate below 1 kB", () => {
      // 2 kbps × 1000 / 8 × 1/90000 s: 1 tick, about 0.0028 bytes.
      const tiny: ExportSizeInput = {
        preset: {
          quality: { kind: "bitrate", value: 1 },
          audioEncoder: "aac",
          audioBitrate: 1,
        },
        streams: "videoAndAudio",
        durationTicks: 1n,
        videoTimeBase: { n: 1, d: 90000 },
      };
      expect(presentSizeEstimate(tiny, formatter)).toEqual({
        key: "export.setup.estimatedSizeBelowOneKilobyte",
      });
      // 2 kbps × 1000 / 8 × 4 s = 1000 bytes, exactly 1 kB.
      expect(
        presentSizeEstimate(
          { ...tiny, durationTicks: 4n, videoTimeBase: { n: 1, d: 1 } },
          formatter,
        ),
      ).toEqual({ key: "export.setup.estimatedSize", values: { size: "1 kB" } });
    });

    it("gives nothing for a preset with no estimate", () => {
      expect(
        presentSizeEstimate(
          {
            ...input,
            preset: { ...input.preset, quality: { kind: "crf", value: 20 } },
          },
          formatter,
        ),
      ).toBeNull();
    });
  });

  describe("the summary keys", () => {
    it("name a message in both catalogs", () => {
      for (const key of [
        "export.setup.sourceResolution",
        "export.setup.sourceFrameRate",
        "export.setup.sourceSampleRate",
        "export.setup.noSourceAudio",
        "export.setup.estimatedSizeBelowOneKilobyte",
        "export.setup.estimatedSize",
        "settings.preset.groupVideo",
        "settings.preset.groupAudio",
      ]) {
        expect(typeof lookup(en, key)).toBe("string");
        expect(typeof lookup(zhCN, key)).toBe("string");
      }
    });

    it("give the counted messages the plural forms of each language", () => {
      for (const [base, placeholders] of [
        ["export.setup.summary", ["{{count}}", "{{fileName}}", "{{duration}}"]],
        ["export.setup.sourceChannels", ["{{count}}"]],
      ] as const) {
        expect(typeof lookup(en, `${base}_one`)).toBe("string");
        // Chinese uses the `other` category alone.
        expect(lookup(zhCN, `${base}_one`)).toBeUndefined();
        for (const message of [
          lookup(en, `${base}_one`),
          lookup(en, `${base}_other`),
          lookup(zhCN, `${base}_other`),
        ]) {
          for (const placeholder of placeholders) {
            expect(message).toContain(placeholder);
          }
        }
      }
    });

    it("label the estimate as approximate", () => {
      expect(en.export.setup.estimatedSize).toContain("about {{size}}");
      expect(zhCN.export.setup.estimatedSize).toContain("约 {{size}}");
    });
  });

  describe("presentSetupBlocker", () => {
    it("returns export.setup.noPresets when preset is null", () => {
      expect(presentSetupBlocker(null, "videoAndAudio")).toEqual({
        key: "export.setup.noPresets",
      });
    });

    it("returns containerMismatch issue values when mov is paired with flac or libopus", () => {
      const movFlac = createPreset({ container: "mov", audioEncoder: "flac" });
      const movOpus = createPreset({ container: "mov", audioEncoder: "libopus" });

      expect(presentSetupBlocker(movFlac, "videoAndAudio")).toEqual({
        key: "settings.field.containerMismatch",
        values: {
          container: "MOV",
          encoder: "flac",
        },
      });

      expect(presentSetupBlocker(movOpus, "videoAndAudio")).toEqual({
        key: "settings.field.containerMismatch",
        values: {
          container: "MOV",
          encoder: "libopus",
        },
      });
    });

    it("pins uppercase container name MOV in containerMismatch blocker values", () => {
      const movFlac = createPreset({ container: "mov", audioEncoder: "flac" });
      const blocker = presentSetupBlocker(movFlac, "videoAndAudio");

      expect(blocker?.values?.container).toBe("MOV");
    });

    it("returns null for compatible container and audio encoder combinations", () => {
      expect(
        presentSetupBlocker(
          createPreset({ container: "mp4", audioEncoder: "aac" }),
          "videoAndAudio",
        ),
      ).toBeNull();
      expect(
        presentSetupBlocker(
          createPreset({ container: "mov", audioEncoder: "aac" }),
          "videoAndAudio",
        ),
      ).toBeNull();
      expect(
        presentSetupBlocker(
          createPreset({ container: "mkv", audioEncoder: "flac" }),
          "videoAndAudio",
        ),
      ).toBeNull();
    });

    // A video-only export writes no audio, and an audio-only export of a MOV preset uses the
    // mp4 muxer, which accepts flac and opus (ADR 036).
    it.each(["videoOnly", "audioOnly"] as const)(
      "does not block a MOV preset with flac or libopus for %s",
      (streams) => {
        for (const audioEncoder of ["flac", "libopus"]) {
          expect(
            presentSetupBlocker(
              createPreset({ container: "mov", audioEncoder }),
              streams,
            ),
          ).toBeNull();
        }
      },
    );

    it.each(["videoAndAudio", "videoOnly", "audioOnly"] as const)(
      "reports a missing preset for %s",
      (streams) => {
        expect(presentSetupBlocker(null, streams)).toEqual({
          key: "export.setup.noPresets",
        });
      },
    );
  });

  describe("resolveExportSetupStepState", () => {
    it("returns loading when settings is null and status is loading", () => {
      expect(
        resolveExportSetupStepState({
          settings: null,
          status: "loading",
        }),
      ).toBe("loading");
    });

    it("returns loading when settings is null and status is idle", () => {
      expect(
        resolveExportSetupStepState({
          settings: null,
          status: "idle",
        }),
      ).toBe("loading");
    });

    it("returns error when settings is null and status is error", () => {
      expect(
        resolveExportSetupStepState({
          settings: null,
          status: "error",
          error: new SettingsError({ code: "invalidSettings" }),
        }),
      ).toBe("error");
    });

    it("returns error when settings is null and error is present regardless of status", () => {
      expect(
        resolveExportSetupStepState({
          settings: null,
          status: "idle",
          error: new SettingsError({ code: "readFailed" }),
        }),
      ).toBe("error");
    });

    it("returns empty when settings is loaded but presets are empty", () => {
      expect(
        resolveExportSetupStepState({
          settings: createSettings([]),
          status: "ready",
        }),
      ).toBe("empty");
    });

    it("returns ready when settings is loaded and presets has items", () => {
      expect(
        resolveExportSetupStepState({
          settings: createSettings([createPreset()]),
          status: "ready",
        }),
      ).toBe("ready");
    });
  });

  describe("presentSetupSettingsSection", () => {
    it("opens the Presets section when the library holds no preset", () => {
      expect(presentSetupSettingsSection("empty")).toBe("presets");
    });

    it("opens the Presets section when the settings file did not load", () => {
      expect(presentSetupSettingsSection("error")).toBe("presets");
    });

    it("offers no section while the settings load or when a preset can be chosen", () => {
      expect(presentSetupSettingsSection("loading")).toBeNull();
      expect(presentSetupSettingsSection("ready")).toBeNull();
    });
  });

  describe("presentPresetOptions", () => {
    // Every encoder that the presets below name works, except the one hardware encoder.
    const probe: Pick<FfmpegState, "status" | "results"> = {
      status: "ready",
      results: [
        { name: "libx264", kind: "video", listed: true, status: "works" },
        { name: "libx265", kind: "video", listed: true, status: "works" },
        { name: "aac", kind: "audio", listed: true, status: "works" },
        { name: "h264_nvenc", kind: "video", listed: false, status: "notListed" },
      ],
    };
    const h264 = createPreset({ id: "h264", name: "H.264 MP4" });
    const hevc = createPreset({
      id: "hevc",
      name: "HEVC MKV",
      container: "mkv",
      videoEncoder: "libx265",
      quality: { kind: "bitrate", value: 8000 },
    });
    const nvenc = createPreset({
      id: "nvenc",
      name: "NVENC",
      videoEncoder: "h264_nvenc",
      quality: { kind: "qualityScale", value: 5 },
    });
    // The step shows no preset, so each item weighs its own default streams: both streams for
    // the presets above.
    const noShown: PresetOptionStreams = {
      shownPresetId: null,
      shownStreams: "videoAndAudio",
      source: WITH_AUDIO,
    };

    it("lists every preset in library order, with its stored name", () => {
      const options = presentPresetOptions(
        createSettings([nvenc, h264, hevc], "h264"),
        probe,
        formatter,
        noShown,
      );
      expect(options.map((option) => [option.id, option.name])).toStrictEqual([
        ["nvenc", "NVENC"],
        ["h264", "H.264 MP4"],
        ["hevc", "HEVC MKV"],
      ]);
    });

    it("marks the default preset, and only that preset", () => {
      const options = presentPresetOptions(
        createSettings([h264, hevc, nvenc], "hevc"),
        probe,
        formatter,
        noShown,
      );
      expect(options.map((option) => option.isDefault)).toStrictEqual([
        false,
        true,
        false,
      ]);
    });

    // The step then selects the first preset (`resolveSetupPresetId`), but that preset is not
    // the default preset, so it carries no badge. The preset list shows no badge either.
    it.each([
      ["names no preset", "gone"],
      ["is unset", undefined],
    ])("marks no preset when the default id %s", (_label, activePresetId) => {
      const settings = createSettings([h264, hevc], activePresetId);
      expect(resolveSetupPresetId(settings, null)).toBe("h264");
      const options = presentPresetOptions(settings, probe, formatter, noShown);
      expect(options.some((option) => option.isDefault)).toBe(false);
    });

    it("gives each item the summary line of the preset list row", () => {
      const options = presentPresetOptions(
        createSettings([h264, hevc, nvenc], "h264"),
        probe,
        formatter,
        noShown,
      );
      expect(options.map((option) => option.summary)).toStrictEqual(
        [h264, hevc, nvenc].map((preset) => presentPresetRowSummary(preset, formatter)),
      );
      expect(options[1]?.summary).toStrictEqual({
        key: "settings.preset.rowSummaryBitrate",
        values: { container: "MKV", encoder: "libx265", value: "8,000" },
      });
    });

    it("shows the audio settings, and none of the video, for an audio source (ADR 109)", () => {
      const lossless = createPreset({
        id: "flac",
        container: "mkv",
        audioEncoder: "flac",
        audioBitrate: undefined,
      });
      // The custom field for the encoder keeps the bitrate of the encoder before it.
      const custom = createPreset({
        id: "alac",
        container: "mp4",
        audioEncoder: "alac",
        audioBitrate: 320,
      });
      const options = presentPresetOptions(
        createSettings([h264, lossless, custom], "h264"),
        probe,
        formatter,
        { ...noShown, source: { audio: noShown.source!.audio, audioOnly: true } },
      );
      expect(options.map((option) => option.summary)).toStrictEqual([
        {
          key: "settings.preset.rowSummaryBitrate",
          values: { container: "MP4", encoder: "aac", value: "320" },
        },
        {
          key: "settings.preset.rowSummaryEncoder",
          values: { container: "MKV", encoder: "flac" },
        },
        {
          key: "settings.preset.rowSummaryEncoder",
          values: { container: "MP4", encoder: "alac" },
        },
      ]);
      for (const catalog of [en, zhCN]) {
        expect(lookup(catalog, "settings.preset.rowSummaryEncoder")).toBe(
          "{{container}} · {{encoder}}",
        );
      }
    });

    it("gives each item the encoder mark of the preset list row", () => {
      const options = presentPresetOptions(
        createSettings([h264, nvenc], "h264"),
        probe,
        formatter,
        noShown,
      );
      expect(options[0]?.encoderMark).toBeNull();
      expect(options[1]?.encoderMark).toStrictEqual(
        presentPresetEncoderMark(probe, nvenc),
      );
      expect(options[1]?.encoderMark).toMatchObject({
        encoderName: "h264_nvenc",
        availability: "unavailable",
        tone: "warning",
      });
    });

    it("lists no item for an empty library", () => {
      expect(
        presentPresetOptions(createSettings([]), probe, formatter, noShown),
      ).toStrictEqual([]);
    });

    it("names only keys that both catalogs define", () => {
      const options = presentPresetOptions(
        createSettings([h264, hevc, nvenc], "h264"),
        probe,
        formatter,
        noShown,
      );
      const keys = options.flatMap((option) => [
        option.summary.key,
        ...(option.encoderMark
          ? [
              option.encoderMark.badgeKey,
              option.encoderMark.titleKey,
              option.encoderMark.reasonKey,
            ]
          : []),
      ]);
      for (const key of [
        ...keys,
        "settings.preset.defaultBadge",
        "export.action.managePresets",
      ]) {
        expect(typeof lookup(en, key)).toBe("string");
        expect(typeof lookup(zhCN, key)).toBe("string");
      }
    });

    it("marks the shown preset for the streams of the effective choice", () => {
      const settings = createSettings([h264, nvenc], "h264");
      const shown = (shownStreams: ExportStreams): PresetOptionStreams => ({
        shownPresetId: "nvenc",
        shownStreams,
        source: WITH_AUDIO,
      });
      expect(
        presentPresetOptions(settings, probe, formatter, shown("videoOnly")).map(
          (option) => option.encoderMark?.encoderName ?? null,
        ),
      ).toStrictEqual([null, "h264_nvenc"]);
      // An audio-only export runs no video encoder.
      expect(
        presentPresetOptions(settings, probe, formatter, shown("audioOnly")).map(
          (option) => option.encoderMark,
        ),
      ).toStrictEqual([null, null]);
    });

    // ADR 087: the step applies the default of a preset when the user selects it, so the item of
    // each other preset weighs the encoders of its own default streams.
    describe("the default streams of each other preset (ADR 087)", () => {
      const withFdk: Pick<FfmpegState, "status" | "results"> = {
        status: "ready",
        results: [
          ...probe.results,
          { name: "libfdk_aac", kind: "audio", listed: false, status: "notListed" },
        ],
      };
      const audioOnlyNvenc = createPreset({
        id: "nvenc-audio",
        videoEncoder: "h264_nvenc",
        defaultStreams: "audioOnly",
      });
      const videoOnlyNvenc = createPreset({
        id: "nvenc-video",
        videoEncoder: "h264_nvenc",
        defaultStreams: "videoOnly",
      });
      const videoOnlyFdk = createPreset({
        id: "fdk-video",
        audioEncoder: "libfdk_aac",
        defaultStreams: "videoOnly",
      });
      const bothFdk = createPreset({ id: "fdk-both", audioEncoder: "libfdk_aac" });
      const settings = createSettings(
        [h264, audioOnlyNvenc, videoOnlyNvenc, videoOnlyFdk, bothFdk],
        "h264",
      );
      const markedNames = (streams: PresetOptionStreams) =>
        presentPresetOptions(settings, withFdk, formatter, streams).map(
          (option) => option.encoderMark?.encoderName ?? null,
        );

      it("weighs the default of each other preset, whatever the choice of the shown one", () => {
        // The effective choice of the shown preset is audio only. It does not apply to the
        // other items.
        expect(
          markedNames({
            shownPresetId: "h264",
            shownStreams: "audioOnly",
            source: WITH_AUDIO,
          }),
        ).toStrictEqual([null, null, "h264_nvenc", null, "libfdk_aac"]);
        // With no shown preset, every item weighs its own default.
        expect(
          markedNames({
            shownPresetId: null,
            shownStreams: "videoOnly",
            source: WITH_AUDIO,
          }),
        ).toStrictEqual([null, null, "h264_nvenc", null, "libfdk_aac"]);
      });

      it("weighs the effective choice of the shown preset, not its default", () => {
        // The user turned on the video of the audio-only preset.
        expect(
          markedNames({
            shownPresetId: "nvenc-audio",
            shownStreams: "videoAndAudio",
            source: WITH_AUDIO,
          }),
        ).toStrictEqual([null, "h264_nvenc", "h264_nvenc", null, "libfdk_aac"]);
        // The user turned on the audio of the video-only preset with the missing encoder.
        expect(
          markedNames({
            shownPresetId: "fdk-video",
            shownStreams: "videoAndAudio",
            source: WITH_AUDIO,
          }),
        ).toStrictEqual([null, null, "h264_nvenc", "libfdk_aac", "libfdk_aac"]);
      });

      it("weighs no video encoder for audio sources (ADR 109)", () => {
        expect(
          markedNames({
            shownPresetId: "h264",
            shownStreams: "audioOnly",
            source: { ...WITH_AUDIO, audioOnly: true },
          }),
        ).toStrictEqual([null, null, null, "libfdk_aac", "libfdk_aac"]);
      });

      it("applies the rule for sources without audio to each default", () => {
        // A source without audio exports the video only, so an audio-only default weighs its
        // video encoder, and no item weighs its audio encoder.
        expect(
          markedNames({
            shownPresetId: "h264",
            shownStreams: "videoOnly",
            source: { audio: null },
          }),
        ).toStrictEqual([null, "h264_nvenc", "h264_nvenc", null, null]);
      });
    });
  });

  describe("presetOptionStreams", () => {
    const shown: PresetOptionStreams = {
      shownPresetId: "shown",
      shownStreams: "audioOnly",
      source: WITH_AUDIO,
    };

    it("gives the effective streams for the shown preset", () => {
      expect(
        presetOptionStreams({ id: "shown", defaultStreams: "videoOnly" }, shown),
      ).toBe("audioOnly");
    });

    it.each([
      ["videoAndAudio", WITH_AUDIO, "videoAndAudio"],
      ["videoOnly", WITH_AUDIO, "videoOnly"],
      ["audioOnly", WITH_AUDIO, "audioOnly"],
      ["videoAndAudio", { audio: null }, "videoOnly"],
      ["videoOnly", { audio: null }, "videoOnly"],
      ["audioOnly", { audio: null }, "videoOnly"],
      ["videoOnly", { ...WITH_AUDIO, audioOnly: true }, "audioOnly"],
    ] as const)(
      "gives the default %s of another preset, with the source %o, as %s",
      (defaultStreams, source, streams) => {
        expect(
          presetOptionStreams({ id: "other", defaultStreams }, { ...shown, source }),
        ).toBe(streams);
      },
    );
  });

  describe("presentSetupEncoderMark", () => {
    const probe: Pick<FfmpegState, "status" | "results"> = {
      status: "ready",
      results: [
        { name: "libx264", kind: "video", listed: true, status: "works" },
        { name: "h264_nvenc", kind: "video", listed: false, status: "notListed" },
        { name: "aac", kind: "audio", listed: true, status: "works" },
        { name: "libfdk_aac", kind: "audio", listed: false, status: "notListed" },
      ],
    };
    const working = createPreset();
    const badVideo = createPreset({ videoEncoder: "h264_nvenc" });
    const badAudio = createPreset({ audioEncoder: "libfdk_aac" });
    const badBoth = createPreset({
      videoEncoder: "h264_nvenc",
      audioEncoder: "libfdk_aac",
    });
    const markedName = (preset: Preset, streams: ExportStreams) =>
      presentSetupEncoderMark(probe, preset, streams)?.encoderName ?? null;

    it("is the mark of the preset list row when the export writes both streams", () => {
      for (const preset of [working, badVideo, badAudio, badBoth]) {
        expect(presentSetupEncoderMark(probe, preset, "videoAndAudio")).toStrictEqual(
          presentPresetEncoderMark(probe, preset),
        );
      }
    });

    it.each([
      ["videoAndAudio", "h264_nvenc", "libfdk_aac", "h264_nvenc"],
      ["videoOnly", "h264_nvenc", null, "h264_nvenc"],
      ["audioOnly", null, "libfdk_aac", "libfdk_aac"],
    ] as const)(
      "marks only the encoders that run for %s",
      (streams, videoMark, audioMark, bothMark) => {
        expect(markedName(badVideo, streams)).toBe(videoMark);
        expect(markedName(badAudio, streams)).toBe(audioMark);
        expect(markedName(badBoth, streams)).toBe(bothMark);
        expect(markedName(working, streams)).toBeNull();
      },
    );
  });
});

describe("the preset test row of the setup step", () => {
  const passed = {
    kind: "result" as const,
    result: { status: "passed" as const, testedAt: 1_790_000_000 },
    stored: true,
  };
  const failed = {
    kind: "result" as const,
    result: {
      status: "failed" as const,
      line: "[mp4] [error] Tag hvc1 incompatible with output codec id '27' (avc1)",
      exitCode: 183,
      testedAt: 1_790_000_000,
    },
    stored: true,
  };

  it("counts an export as busy only while it holds the export slot", () => {
    expect(isExportBusy("preparing")).toBe(true);
    expect(isExportBusy("running")).toBe(true);
    expect(isExportBusy("publishing")).toBe(true);
    for (const status of ["idle", "finished", "canceled", "failed"] as const) {
      expect(isExportBusy(status), status).toBe(false);
    }
  });

  it("offers Test before a result and Test Again after a result or a refusal", () => {
    expect(presentSetupPresetTest({ kind: "none" }, "idle")).toEqual({
      status: {
        tone: "neutral",
        icon: null,
        message: { key: "settings.presetTest.notTested" },
        line: null,
        lineMessage: null,
      },
      actionKey: "settings.presetTest.test",
      actionDisabled: false,
    });
    expect(presentSetupPresetTest(passed, "idle").actionKey).toBe(
      "settings.presetTest.testAgain",
    );
    expect(
      presentSetupPresetTest(
        { kind: "error", error: new PresetTestError("ffmpegPairMissing") },
        "idle",
      ).actionKey,
    ).toBe("settings.presetTest.testAgain");
  });

  it("shows the first line of a failure under its sentence", () => {
    expect(presentSetupPresetTest(failed, "idle").status).toEqual({
      tone: "destructive",
      icon: "failed",
      message: { key: "settings.presetTest.failed" },
      line: "[mp4] [error] Tag hvc1 incompatible with output codec id '27' (avc1)",
      lineMessage: null,
    });
  });

  it("turns the action off while the test runs and while an export runs", () => {
    expect(presentSetupPresetTest({ kind: "running" }, "idle").actionDisabled).toBe(
      true,
    );
    expect(presentSetupPresetTest(passed, "running").actionDisabled).toBe(true);
    expect(presentSetupPresetTest(passed, "finished").actionDisabled).toBe(false);
  });

  it("never blocks the export, whatever the result", () => {
    // The blocker of the step reads the preset and the streams only (ADR 006: a result is
    // information).
    const preset: Preset = {
      id: "p",
      name: "P",
      container: "mp4",
      defaultStreams: "videoAndAudio",
      videoEncoder: "libx264",
      audioEncoder: "aac",
      audioSampleRate: "source",
      audioChannels: "source",
      audioGainTenthsDb: 0,
      adjustAudioGainByDefault: false,
      quality: { kind: "crf", value: 20 },
      resolution: "source",
      frameRate: "source",
      pixelFormat: "yuv420p",
      videoOptions: [{ name: "tag", value: "hvc1" }],
      audioOptions: [],
    };
    expect(presentSetupBlocker(preset, "videoAndAudio")).toBeNull();
  });
});

describe("decideSetupAutoTest", () => {
  const base = {
    readAtOpen: 3,
    readPublished: 4,
    storedStatus: "ready" as const,
    storedReading: false,
    view: { kind: "none" as const },
    exportStatus: "idle" as const,
  };
  const storedPass = {
    kind: "result" as const,
    result: { status: "passed" as const, testedAt: 1_790_000_000 },
    stored: true,
  };

  it("tests the preset once the read of this opening finds no stored result for it", () => {
    expect(decideSetupAutoTest(base)).toBe("run");
  });

  it("tests again a preset whose result Rust did not store, or whose last test was refused", () => {
    // An export overlapped the earlier test, so Rust did not store its result.
    expect(
      decideSetupAutoTest({ ...base, view: { ...storedPass, stored: false } }),
    ).toBe("run");
    expect(
      decideSetupAutoTest({
        ...base,
        view: { kind: "error", error: new PresetTestError("exportRunning") },
      }),
    ).toBe("run");
  });

  it("waits for a read that started after the opening, and for a read after a new binary", () => {
    // The read whose outcome the store holds started before or at the opening.
    expect(decideSetupAutoTest({ ...base, readPublished: 3 })).toBe("wait");
    expect(decideSetupAutoTest({ ...base, readPublished: 2 })).toBe("wait");
    expect(decideSetupAutoTest({ ...base, storedStatus: "loading" })).toBe("wait");
    expect(decideSetupAutoTest({ ...base, storedStatus: "idle" })).toBe("wait");
  });

  it("waits while a read of the stored results is in flight (ADR 090)", () => {
    expect(decideSetupAutoTest({ ...base, storedReading: true })).toBe("wait");
    expect(
      decideSetupAutoTest({ ...base, storedReading: true, view: storedPass }),
    ).toBe("wait");
  });

  it("skips a preset that has a stored result or a test that runs", () => {
    expect(decideSetupAutoTest({ ...base, view: storedPass })).toBe("skip");
    expect(decideSetupAutoTest({ ...base, view: { kind: "running" } })).toBe("skip");
  });

  it("skips when the stored results could not be read, and while an export runs", () => {
    expect(decideSetupAutoTest({ ...base, storedStatus: "error" })).toBe("skip");
    expect(decideSetupAutoTest({ ...base, exportStatus: "running" })).toBe("skip");
  });
});

// ADR 090: a new revision of the document changes the tested fields of the preset of the step.
// The stored result of the old fields no longer shows, and the read that the new revision starts
// decides the test of the new fields.
describe("the setup step after a new revision changes the tested fields of its preset", () => {
  const x264 = createPreset({ id: "p", videoEncoder: "libx264" });
  const x265 = createPreset({ id: "p", videoEncoder: "libx265" });
  const TESTED_AT = 1_790_000_000;

  /** Lets every queued promise and timer of the stores settle. */
  function flush(): Promise<void> {
    return new Promise((resolve) => setTimeout(resolve, 0));
  }

  /**
   * The stores of the main window: a settings store and the preset test store. Each read of the
   * stored results waits until the test answers it. The fake Rust then returns a stored pass
   * for each preset of the document whose tested fields are in `cache`, with that preset.
   * `openStep` mounts a setup step, as `PresetTestRow` does: it notes the newest read that had
   * started, and starts the sync on the two sources (`subscribePresetTestSources`). The event
   * subscription of the sync resolves when the test calls `subscribed`, and the sync then
   * starts the read of the opening.
   */
  function createMainWindow(cache: readonly Preset[]) {
    const settings = createSettingsStore(
      {},
      {
        status: "ready",
        settings: {
          schemaVersion: 5,
          revision: 1,
          presets: [x264],
          activePresetId: "p",
        },
      },
    );
    const answers: Array<() => void> = [];
    const store = createPresetTestStore({
      presetTestResults: () => {
        // Rust reads the file when the command runs.
        const presets = settings.getState().settings?.presets ?? [];
        return new Promise<PresetTestEntry[]>((resolve) => {
          answers.push(() =>
            resolve(
              presets.flatMap((preset) =>
                cache.some(
                  (cached) =>
                    presetTestFingerprint(cached) === presetTestFingerprint(preset),
                )
                  ? [{ presetId: preset.id, preset, result: pass() }]
                  : [],
              ),
            ),
          );
        });
      },
    });
    const openStep = () => {
      const readAtOpen = store.getState().storedReadStarted;
      let subscribed: () => void = () => undefined;
      const subscription = new Promise<UnlistenFn>((resolve) => {
        subscribed = () => resolve(() => undefined);
      });
      const stop = startPresetTestSync({
        store,
        subscribeTested: () => subscription,
        ownLabel: "main",
        subscribeSources: (handlers) =>
          subscribePresetTestSources(handlers, {
            settings,
            ffmpeg: createFfmpegStore(),
          }),
      });
      /** The decision of the step for `preset`, from the state that the step renders. */
      const decide = (preset: Preset) => {
        const state = store.getState();
        return decideSetupAutoTest({
          readAtOpen,
          readPublished: state.storedReadPublished,
          storedStatus: state.storedStatus,
          storedReading: state.storedReading,
          view: selectPresetTestView(state, preset, preset),
          exportStatus: "idle",
        });
      };
      return { decide, subscribed: () => subscribed(), stop };
    };
    /** Answers the reads in flight, and lets their results publish. */
    const answerReads = async () => {
      await flush();
      for (const answer of answers.splice(0)) {
        answer();
      }
      await flush();
    };
    return { settings, store, openStep, answerReads };
  }

  function pass(): PresetTestResult {
    return { status: "passed", testedAt: TESTED_AT };
  }

  /** Another window changes the encoder of the preset to libx265, and this window adopts it. */
  function changeEncoder(settings: ReturnType<typeof createMainWindow>["settings"]) {
    settings.getState().adoptExternal({
      schemaVersion: 5,
      revision: 2,
      presets: [x265],
      activePresetId: "p",
    });
  }

  it("waits for the read of the new revision, and skips the test when it finds a stored result", async () => {
    const main = createMainWindow([x264, x265]);
    const step = main.openStep();
    step.subscribed();
    expect(step.decide(x264)).toBe("wait");
    await main.answerReads();
    expect(step.decide(x264)).toBe("skip");

    changeEncoder(main.settings);
    // The read of the new revision is in flight, and the pass of libx264 no longer shows.
    expect(main.store.getState().storedReading).toBe(true);
    expect(selectPresetTestView(main.store.getState(), x265, x265)).toEqual({
      kind: "none",
    });
    expect(step.decide(x265)).toBe("wait");

    await main.answerReads();
    expect(selectPresetTestView(main.store.getState(), x265, x265)).toEqual({
      kind: "result",
      result: pass(),
      stored: true,
    });
    expect(step.decide(x265)).toBe("skip");
    step.stop();
  });

  it("tests the new fields after the read of the new revision finds no stored result for them", async () => {
    const main = createMainWindow([x264]);
    const step = main.openStep();
    step.subscribed();
    await main.answerReads();
    expect(step.decide(x264)).toBe("skip");

    changeEncoder(main.settings);
    expect(step.decide(x265)).toBe("wait");

    await main.answerReads();
    expect(step.decide(x265)).toBe("run");
    step.stop();
  });

  it("decides on a read that started after a reopening, not on a read in flight before it", async () => {
    const main = createMainWindow([x264, x265]);
    const first = main.openStep();
    first.subscribed();
    await main.answerReads();
    expect(first.decide(x264)).toBe("skip");

    // A read for libx264 starts, such as for a test of the other window, and the step closes
    // while it is in flight. The store of the window keeps the read.
    void main.store.getState().refreshStored();
    first.stop();

    // The Settings window saves libx265, which has a stored pass. The main window adopts the
    // document, and with no sync mounted, no read starts.
    changeEncoder(main.settings);

    // The step opens again. Its event subscription has not resolved, so its read has not
    // started, and the read from before the opening publishes first.
    const second = main.openStep();
    await main.answerReads();
    expect(main.store.getState().storedReading).toBe(false);
    expect(selectPresetTestView(main.store.getState(), x265, x265)).toEqual({
      kind: "none",
    });
    // That read holds the file from before the opening, so it does not decide.
    expect(second.decide(x265)).toBe("wait");

    // The read of the opening starts and finds the stored pass of libx265.
    second.subscribed();
    await main.answerReads();
    expect(second.decide(x265)).toBe("skip");
    second.stop();
  });
});

describe("the setup step of a copy of the audio (ADR 048)", () => {
  it("estimates no size while the audio is copied, whose bitrate the probe does not report", () => {
    const bitrate = createPreset({ quality: { kind: "bitrate", value: 8000 } });
    const input: ExportSizeInput = {
      preset: bitrate,
      streams: "videoAndAudio",
      durationTicks: 900_000n,
      videoTimeBase: { n: 1, d: 90_000 },
    };
    expect(estimateExportBytes(input)).not.toBeNull();
    expect(estimateExportBytes({ ...input, audioMode: "encode" })).toStrictEqual(
      estimateExportBytes(input),
    );
    expect(estimateExportBytes({ ...input, audioMode: "copy" })).toBeNull();
    expect(
      estimateExportBytes({ ...input, streams: "audioOnly", audioMode: "copy" }),
    ).toBeNull();
    // An export of the video only writes no audio, so the mode changes nothing.
    expect(
      estimateExportBytes({ ...input, streams: "videoOnly", audioMode: "copy" }),
    ).toStrictEqual(estimateExportBytes({ ...input, streams: "videoOnly" }));
  });
});
