import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterAll, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import type { McpStatus } from "@/features/mcp/types";
import { en, initI18n, zhCN } from "@/i18n";
import { AiButton } from "./AiButton";

const LOADING: McpStatusView = { phase: "loading", status: null };

// A static render reads the initial state of a store, so the status comes from here instead.
const mcp = vi.hoisted(() => ({ view: null as McpStatusView | null }));

vi.mock("@/features/mcp/statusMonitor", () => ({
  mcpStatusMonitor: { start: () => () => {} },
  useMcpStatus: <T>(selector: (view: McpStatusView) => T): T =>
    selector(mcp.view ?? { phase: "loading", status: null }),
}));

const withStatus = (change: Partial<McpStatus>): McpStatusView => ({
  phase: "ready",
  status: {
    revision: 1,
    running: false,
    url: null,
    busy: false,
    error: null,
    ...change,
  },
});

/** Each state with a dot, and the key of its text. */
const DOT_STATES = [
  ["running", withStatus({ running: true }), "aiRunning"],
  ["busy", withStatus({ busy: true }), "aiBusy"],
  ["error", withStatus({ error: "startFailed" }), "aiError"],
] as const;

const LANGUAGES = [
  ["en", en],
  ["zh-CN", zhCN],
] as const;

const DOT_PATTERN = /<span[^>]*data-indicator="([^"]*)"[^>]*><\/span>/;

/** The opening tag of the button, the markup in it, and the text that describes it. */
function render(view: McpStatusView): { tag: string; content: string; state: string } {
  mcp.view = view;
  const markup = renderToStaticMarkup(
    createElement(TooltipProvider, null, createElement(AiButton)),
  );
  const [, tag = "", content = ""] =
    /(<button[^>]*>)([\s\S]*?)<\/button>/.exec(markup) ?? [];
  const stateId = /aria-describedby="([^"]*)"/.exec(tag)?.[1] ?? "";
  const [, state = ""] = markup.split(` id="${stateId}"`);
  return { tag, content, state: /^[^>]*>([^<]*)</.exec(state)?.[1] ?? "" };
}

async function showLanguage(language: "en" | "zh-CN"): Promise<void> {
  await initI18n({ storage: null, systemLanguages: [], initialPreference: language });
}

beforeEach(() => showLanguage("en"));
afterAll(() => showLanguage("en"));

describe("the AI button", () => {
  it.each(LANGUAGES)(
    "shows its label beside the icon, with the same name, in %s",
    async (language, catalog) => {
      await showLanguage(language);
      const label = catalog.transport.action.ai;
      for (const view of [LOADING, ...DOT_STATES.map(([, state]) => state)]) {
        const { tag, content } = render(view);
        expect(tag).toContain(`aria-label="${label}"`);
        expect(content).toContain("lucide-sparkles");
        // The label is the only text in the button, and no class hides it.
        expect(content.replace(/<[^>]*>/g, "")).toBe(label);
        expect(content).not.toContain("sr-only");
      }
    },
  );

  it.each(LANGUAGES)("describes each state in %s", async (language, catalog) => {
    await showLanguage(language);
    const texts = catalog.transport.state;
    expect(render(LOADING).state).toBe(texts.aiOff);
    for (const [, view, key] of DOT_STATES) {
      expect(render(view).state).toBe(texts[key]);
    }
  });

  it("adds only a dot at the icon for a state, so the button keeps its size", () => {
    const off = render(LOADING);
    expect(off.content).not.toMatch(DOT_PATTERN);
    for (const [indicator, view] of DOT_STATES) {
      const { tag, content } = render(view);
      const [dot = "", shown] = DOT_PATTERN.exec(content) ?? [];
      expect(shown).toBe(indicator);
      expect(dot).toMatch(/[" ]absolute[" ]/);
      expect(dot).toContain('aria-hidden="true"');
      // The dot is in the box of the icon, which ends before the label starts.
      expect(content).toContain(`</svg>${dot}</span><span`);
      expect(tag).toBe(off.tag);
      expect(content.replace(dot, "")).toBe(off.content);
    }
  });

  it("has no border and no fill at rest, and the ring of the dot follows its surface", () => {
    const { tag, content } = render(withStatus({ running: true }));
    expect(tag).toContain('data-variant="tool-ghost"');
    // A class with no modifier applies at rest. The transparent border only keeps the size.
    const atRest = (/ class="([^"]*)"/.exec(tag)?.[1] ?? "")
      .split(" ")
      .filter((name) => !name.includes(":"));
    expect(atRest.filter((name) => /^(border|bg)-/.test(name)).sort()).toEqual([
      "bg-clip-padding",
      "border-transparent",
    ]);

    const [dot = ""] = DOT_PATTERN.exec(content) ?? [];
    expect(dot).toMatch(/[" ]ring-background[" ]/);
    expect(dot).toContain("group-hover/button:ring-tool-ghost-hover");
    expect(dot).toContain("group-active/button:ring-tool-ghost-active");
  });
});

describe("the place of the AI button in the transport bar", () => {
  it("is the right end of the bar, after Subtitles and the volume", () => {
    // The bar reads stores that have no server snapshot, so this test reads its source.
    const source = readFileSync(
      fileURLToPath(new URL("./TransportBar.tsx", import.meta.url)),
      "utf8",
    );
    const match =
      /<SubtitlesButton \/>[\s\S]*<VolumeControl \/>[\s\S]*<div className="([^"]*)">\s*<AiButton \/>\s*<\/div>\s*<\/div>\s*<\/section>/.exec(
        source,
      );
    expect(match).not.toBeNull();
    expect(match?.[1]?.split(" ")).toContain("ml-auto");
  });
});
