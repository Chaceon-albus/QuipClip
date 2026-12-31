import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MCP_CLIENT_FILES, MCP_CLIENT_IDS } from "@/features/mcp/clientConfig";
import { en, initI18n, zhCN } from "@/i18n";
import { INITIAL_MANUAL_VIEW, settleManualView, type ManualView } from "./aiManualView";
import { INITIAL_AI_WINDOW_STATE, type AiWindowState } from "./aiWindowController";
import { AiHttpSection } from "./AiHttpSection";

const SERVER_URL = "http://127.0.0.1:49152/mcp";

async function showLanguage(language: "en" | "zh-CN"): Promise<void> {
  await initI18n({ storage: null, systemLanguages: [], initialPreference: language });
}

beforeAll(() => showLanguage("en"));
afterAll(() => showLanguage("en"));

describe("the view of the manual setup", () => {
  /** The view after each value of `isHttpPreferred`, in order. */
  const settle = (shown: ManualView, ...steps: boolean[]) =>
    steps.reduce(settleManualView, shown);

  it("starts closed with stdio, and stays so while clients can pair", () => {
    expect(INITIAL_MANUAL_VIEW).toMatchObject({ isOpen: false, method: "stdio" });
    expect(settle(INITIAL_MANUAL_VIEW, false, false)).toBe(INITIAL_MANUAL_VIEW);
  });

  it("opens direct HTTP when no client can pair any more", () => {
    for (const isOpen of [false, true]) {
      expect(settle({ ...INITIAL_MANUAL_VIEW, isOpen }, true)).toEqual({
        isOpen: true,
        method: "http",
        isHttpPreferred: true,
      });
    }
  });

  it("keeps what the user does then, at each later render", () => {
    const opened = settle(INITIAL_MANUAL_VIEW, true);
    for (const choice of [
      { ...opened, isOpen: false },
      { ...opened, method: "stdio" },
    ] as const) {
      expect(settle(choice, true, true)).toBe(choice);
    }
  });

  it("stays open when the pairing stops for a moment or works again", () => {
    // Regenerate is in the section, so the section must not close below the focus.
    const opened = settle(INITIAL_MANUAL_VIEW, true);
    for (const steps of [[false], [false, true]]) {
      expect(settle(opened, ...steps)).toMatchObject({ isOpen: true, method: "http" });
    }
    const chosen: ManualView = { ...INITIAL_MANUAL_VIEW, isOpen: true, method: "http" };
    expect(settle(chosen, false)).toBe(chosen);
  });
});

describe("direct HTTP", () => {
  const actions = {
    copy: () => Promise.resolve(),
    rotateToken: () => Promise.resolve(),
    setClient: () => {},
  };
  const render = (
    isRunning: boolean | undefined,
    change: Partial<AiWindowState> = {},
  ) =>
    renderToStaticMarkup(
      createElement(AiHttpSection, {
        url: isRunning ? SERVER_URL : null,
        state: { ...INITIAL_AI_WINDOW_STATE, ...change },
        isRunning,
        isLocked: false,
        actions,
      }),
    );

  it("asks for the server while it is off, with nothing to copy, in both languages", async () => {
    for (const [language, { aiWindow }] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const markup = render(false);
      expect(markup).toContain(aiWindow.http.hint);
      expect(markup).toContain(aiWindow.http.off);
      expect(markup).not.toContain("<button");
      for (const text of [aiWindow.address, aiWindow.tokenHidden, "••••"]) {
        expect(markup).not.toContain(text);
      }
      expect(render(true)).not.toContain(aiWindow.http.off);
    }
  });

  it("has only its hint while the window has no status", () => {
    const markup = render(undefined);
    expect(markup).toContain(en.aiWindow.http.hint);
    expect(markup).not.toContain(en.aiWindow.http.off);
    expect(markup).not.toContain("<button");
  });

  it("has the configuration, its place and the warning for each AI tool", () => {
    const { clients, copyConfig, location, warning } = en.aiWindow;
    for (const client of MCP_CLIENT_IDS) {
      const place =
        MCP_CLIENT_FILES[client] ??
        (client === "vsCode" ? location.vsCode : location.generic);
      const markup = render(true, { client });
      for (const text of [
        `>${clients[client]}</span>`,
        copyConfig,
        place,
        SERVER_URL,
        warning.token,
      ]) {
        expect(markup, client).toContain(text);
      }
      expect(markup.match(/role="combobox"/g)).toHaveLength(1);
    }
  });
});
