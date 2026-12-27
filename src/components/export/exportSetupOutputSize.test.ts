import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { OutputSize } from "@/features/export/outputSize";
import type { ExportSourceFacts } from "@/features/export/outputSummary";
import { WHOLE_EXPORT_SCOPE } from "@/features/export/scope";
import { createPresetDraft } from "@/features/settings/presetDocument";
import { settingsStore } from "@/features/settings/store";
import { initI18n } from "@/i18n";
import { ExportSetup, type ExportSetupProps } from "./ExportSetup";

vi.mock("./useExportSourceFacts", () => ({
  useExportSourceFacts: (): ExportSourceFacts => ({
    output: {
      width: 320,
      height: 180,
      avgFrameRate: null,
      rFrameRate: null,
      audio: null,
    },
    copyProbe: null,
    copySegmentCount: 1,
  }),
}));

const preset = { ...createPresetDraft("p", "P"), resolution: "source" as const };

beforeAll(async () => {
  await initI18n();
  // A render without a page reads the first state of each store.
  const state = settingsStore.getInitialState();
  vi.spyOn(settingsStore, "getInitialState").mockReturnValue({
    ...state,
    status: "ready",
    settings: { schemaVersion: 5, revision: 1, presets: [preset], activePresetId: "p" },
  });
});

/** The picture sizes in the text of the setup step. */
function shownSizes(outputSize: OutputSize | null): string[] {
  const props: ExportSetupProps = {
    scope: WHOLE_EXPORT_SCOPE,
    outputSize,
    selectedPresetId: preset.id,
    selectedPreset: preset,
    blocker: null,
    onSelect: vi.fn(),
    streamChoice: { video: true, audio: true },
    onStreamChange: vi.fn(),
    copyAudio: false,
    onCopyAudioChange: vi.fn(),
    adjustGain: false,
    onAdjustGainChange: vi.fn(),
    adjustAvailable: false,
    adjustDescriptionIds: { measured: "m", issue: "g" },
    gainText: "",
    onGainTextChange: vi.fn(),
    measurement: { status: "idle", generation: 0 },
    onOpenSettings: vi.fn(),
  };
  const page = createElement(TooltipProvider, null, createElement(ExportSetup, props));
  return renderToStaticMarkup(page).match(/\d+ × \d+/g) ?? [];
}

it("shows the size that Rust gave, or else the size that the page knows (ADR 104)", () => {
  expect(shownSizes(null)).toEqual(["320 × 180"]);
  expect(shownSizes({ width: 640, height: 480 })).toEqual(["640 × 480"]);
});
