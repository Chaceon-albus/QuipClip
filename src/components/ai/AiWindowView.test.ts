import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import type { McpStatus } from "@/features/mcp/types";
import { en, initI18n, zhCN } from "@/i18n";
import { INITIAL_AI_WINDOW_STATE, type AiWindowState } from "./aiWindowController";
import { AiWindowView } from "./AiWindowView";

/** The addresses of two running copies of QuipClip. */
const SERVER_URL = "http://127.0.0.1:49152/mcp";
const OTHER_URL = "http://127.0.0.1:50001/mcp";

const OFF: McpStatusView = {
  phase: "ready",
  status: { revision: 1, running: false, url: null, busy: false, error: null },
};
const on = (url: string, busy = false): McpStatusView => ({
  phase: "ready",
  status: { revision: 2, running: true, url, busy, error: null },
});
const ON = on(SERVER_URL);

const actions = {
  setEnabled: () => Promise.resolve(),
  rotateToken: () => Promise.resolve(),
  copy: () => Promise.resolve(),
  setClient: () => {},
};

function render(view: McpStatusView, change: Partial<AiWindowState> = {}): string {
  return renderToStaticMarkup(
    createElement(AiWindowView, {
      view,
      state: { ...INITIAL_AI_WINDOW_STATE, ...change },
      actions,
    }),
  );
}

/** The tag of the switch. */
const switchOf = (markup: string) =>
  /<button[^>]*role="switch"[^>]*>/.exec(markup)?.[0];

async function showLanguage(language: "en" | "zh-CN"): Promise<void> {
  await initI18n({ storage: null, systemLanguages: [], initialPreference: language });
}

beforeAll(() => showLanguage("en"));
afterAll(() => showLanguage("en"));

describe("AiWindowView", () => {
  it("offers only the switch while the server is off, and names the risk before it starts", () => {
    const markup = render(OFF);
    expect(switchOf(markup)).toContain('aria-checked="false"');
    expect(markup).toContain(en.aiWindow.hint);
    expect(markup).toContain(en.aiWindow.warning.privacy);
    expect(markup).not.toContain(en.aiWindow.copyConfig);
    expect(markup).not.toContain("127.0.0.1");
  });

  it("shows the address, the masked token and both warnings while the server runs", () => {
    const markup = render(ON);
    expect(switchOf(markup)).toContain('aria-checked="true"');
    expect(markup).toContain(SERVER_URL);
    expect(render(on(OTHER_URL))).toContain(OTHER_URL);
    expect(markup).toContain("••••");
    for (const text of [
      en.aiWindow.tokenHidden,
      en.aiWindow.regenerate,
      en.aiWindow.copyConfig,
      en.aiWindow.warning.token,
      en.aiWindow.warning.privacy,
    ]) {
      expect(markup).toContain(text);
    }
    for (const name of [
      en.aiWindow.copyAddress,
      en.aiWindow.copyToken,
      en.aiWindow.regenerateToken,
    ]) {
      expect(markup).toContain(`aria-label="${name}"`);
    }
  });

  it("moves the switch at once, and keeps it enabled during the start", () => {
    const starting = switchOf(render(OFF, { action: "enabling" }));
    expect(starting).toContain('aria-checked="true"');
    expect(starting).toContain('aria-busy="true"');
    expect(starting).not.toMatch(/ disabled/);
    expect(switchOf(render(ON, { action: "disabling" }))).toContain(
      'aria-checked="false"',
    );
  });

  it("locks the copies and the AI tool during a copy or a change, but never the way to end the access", () => {
    /** The tag of the button that has `text` in its name or its content. */
    const buttonOf = (markup: string, text: string) => {
      const start = markup.lastIndexOf("<button", markup.indexOf(text));
      return markup.slice(start, markup.indexOf(">", start));
    };
    const { copyAddress, copyToken, copyConfig, regenerateToken } = en.aiWindow;
    const copies = [`"${copyAddress}"`, `"${copyToken}"`, copyConfig];
    const selectOf = (markup: string) =>
      /<button[^>]*role="combobox"[^>]*>/.exec(markup)?.[0];

    for (const markup of [
      render(ON, { isCopying: true }),
      render(ON, { action: "rotating" }),
      render(on(SERVER_URL, true)),
    ]) {
      for (const text of copies) {
        // `disabled` would drop the focus of the button that the user pressed.
        expect(buttonOf(markup, text)).toContain('aria-disabled="true"');
        expect(buttonOf(markup, text)).not.toContain(' disabled=""');
      }
      expect(selectOf(markup)).toContain(' disabled=""');
      for (const tag of [switchOf(markup), buttonOf(markup, `"${regenerateToken}"`)]) {
        expect(tag).toContain("<button");
        expect(tag).not.toContain('aria-disabled="true"');
        expect(tag).not.toContain(' disabled=""');
      }
    }

    const free = render(ON);
    expect(free).not.toContain('aria-disabled="true"');
    expect(selectOf(free)).toBeDefined();
    expect(selectOf(free)).not.toContain(' disabled=""');
  });

  it("has one status line, and says there that the server changes", () => {
    for (const [view, text] of [
      [ON, en.aiWindow.status.on],
      [on(SERVER_URL, true), en.aiWindow.status.busy],
    ] as const) {
      const markup = render(view);
      expect(markup.match(/role="status"/g)).toHaveLength(1);
      expect(markup.split(text)).toHaveLength(2);
    }
  });

  it("confirms a new token in the status line, which a screen reader speaks", () => {
    const markup = render(ON, { hasNewToken: true });
    const start = markup.indexOf('role="status"');
    expect(markup.slice(start, markup.indexOf("</p>", start))).toContain(
      en.aiWindow.status.regenerated,
    );
    expect(markup.match(/role="status"/g)).toHaveLength(1);
    expect(markup).not.toContain(en.aiWindow.status.on);
  });

  it("does not cut the address or the name of the AI tool", () => {
    const markup = render(ON);
    expect(/<code[^>]*>/.exec(markup)?.[0]).not.toContain("truncate");
    expect(/<button[^>]*role="combobox"[^>]*>/.exec(markup)?.[0]).toContain(
      "min-w-max",
    );
    // Each of the three rows puts its label above its value in a narrow window.
    expect(markup.match(/max-\[420px\]:flex-col/g)).toHaveLength(3);
  });

  it("has no switch to press before the status is there", () => {
    expect(switchOf(render({ phase: "loading", status: null }))).toMatch(/ disabled/);
  });

  it("shows a problem as an alert", () => {
    expect(render(OFF)).not.toContain('role="alert"');
    const markup = render({
      phase: "ready",
      status: {
        revision: 3,
        running: false,
        url: null,
        busy: false,
        error: "startFailed",
      },
    });
    expect(markup).toContain('role="alert"');
    expect(markup).toContain(en.aiWindow.error.startFailed);
  });

  it("says what to do about a project that is not available, with no text of the system", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const markup = render({
        phase: "ready",
        status: {
          revision: 3,
          running: false,
          url: null,
          busy: false,
          error: "projectUnavailable",
        },
      });
      expect(markup).toContain('role="alert"');
      expect(markup).toContain(catalog.aiWindow.error.projectUnavailable);
      expect(markup).not.toContain("<details");
    }
  });

  it("offers the text of the system below the problem that it explains", async () => {
    const detail = "Address already in use (os error 48)";
    const failed = (change: Partial<McpStatus> = {}): McpStatusView => ({
      phase: "ready",
      status: {
        revision: 3,
        running: false,
        url: null,
        busy: false,
        error: "startFailed",
        detail,
        ...change,
      },
    });

    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const markup = render(failed());
      const alert = markup.indexOf('role="alert"');
      const details = markup.indexOf("<details");
      expect(alert).toBeGreaterThan(-1);
      expect(details).toBeGreaterThan(alert);
      // The translated message is the alert, and the text of the system is only in the disclosure.
      expect(markup.slice(alert, details)).toContain(
        catalog.aiWindow.error.startFailed,
      );
      expect(markup.slice(0, details)).not.toContain(detail);
      const disclosure = markup.slice(details, markup.indexOf("</details>"));
      expect(disclosure).toContain(detail);
      expect(disclosure).toContain(catalog.settings.speech.details.show);
      expect(disclosure).toContain(catalog.common.diagnostic.copy);
    }

    // It goes away with the problem: during the next start, and while the server changes.
    for (const markup of [
      render(failed(), { action: "enabling" }),
      render(failed({ busy: true })),
      render(failed({ detail: undefined })),
      render(OFF),
      render(ON, { copyFailure: "clipboard" }),
    ]) {
      expect(markup).not.toContain("<details");
      expect(markup).not.toContain(detail);
    }
  });

  it("names the place of the configuration for the selected tool", () => {
    expect(render(ON, { client: "geminiCli" })).toContain("~/.gemini/settings.json");
    expect(render(ON, { client: "generic" })).toContain(en.aiWindow.location.generic);
  });

  it("speaks Chinese", async () => {
    await showLanguage("zh-CN");
    const markup = render(ON);
    expect(markup).toContain(zhCN.aiWindow.enable);
    expect(markup).toContain(zhCN.aiWindow.warning.token);
    expect(markup).toContain(zhCN.aiWindow.warning.privacy);
    expect(markup).not.toContain(en.aiWindow.enable);
    await showLanguage("en");
  });
});

describe("the consent of the user", () => {
  it("names the data, the limit, the provider and the next project, in both languages", () => {
    for (const [{ aiWindow }, parts] of [
      [
        en,
        [
          "timeline",
          "media information",
          "playback state",
          "subtitles",
          "waveform levels",
          "current project",
          "read-only",
          "AI provider",
          "another project",
          "off and on again",
          "copy the new configuration",
        ],
      ],
      [
        zhCN,
        [
          "时间轴",
          "媒体信息",
          "播放状态",
          "字幕",
          "波形电平",
          "当前项目",
          "不能修改",
          "AI 服务提供商",
          "其他项目",
          "关闭此开关再重新开启",
          "复制新配置",
        ],
      ],
    ] as const) {
      for (const part of parts) {
        expect(aiWindow.warning.privacy).toContain(part);
      }
    }
  });

  it("describes the switch while it is off, after the status", () => {
    /** The markup of each element that describes the switch, in order. */
    const descriptionsOf = (markup: string) => {
      const ids = /aria-describedby="([^"]*)"/.exec(switchOf(markup) ?? "")?.[1] ?? "";
      return ids.split(" ").map((id) => {
        const start = markup.indexOf(` id="${id}"`);
        return markup.slice(start, markup.indexOf("</p>", start));
      });
    };
    const { status, warning } = en.aiWindow;

    const off = descriptionsOf(render(OFF));
    expect(off).toHaveLength(2);
    expect(off[0]).toContain(status.off);
    expect(off[1]).toContain(warning.privacy);

    const running = descriptionsOf(render(ON));
    expect(running).toHaveLength(1);
    expect(running[0]).toContain(status.on);
  });

  it("shows one time, before the start and while the server runs", () => {
    for (const view of [OFF, ON]) {
      expect(render(view).split(en.aiWindow.warning.privacy)).toHaveLength(2);
    }
  });
});

describe("the names of the buttons", () => {
  it("contain the text that shows, in both languages", () => {
    // A user of voice control says the text that shows (WCAG 2.5.3).
    for (const { aiWindow, common } of [en, zhCN]) {
      expect(aiWindow.copyAddress).toContain(common.diagnostic.copy);
      expect(aiWindow.copyToken).toContain(common.diagnostic.copy);
      expect(aiWindow.regenerateToken).toContain(aiWindow.regenerate);
    }
  });
});
