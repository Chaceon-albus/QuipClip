import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MCP_PAIRING_OFF, type McpPairingState } from "@/features/mcp/pairingMonitor";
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
  setMediaAccess: () => {},
  rotateToken: () => Promise.resolve(),
  copy: () => Promise.resolve(),
  copyPrompt: () => Promise.resolve(),
  copySetup: () => Promise.resolve(),
  refreshCode: () => Promise.resolve(),
  disconnect: () => Promise.resolve(),
  setClient: () => {},
};

const CODE = "QC-K7MX-8256-3941";
const PAIRING: McpPairingState = {
  ...MCP_PAIRING_OFF,
  phase: "ready",
  code: CODE,
  remainingMs: 90_000,
};

function render(
  view: McpStatusView,
  change: Partial<AiWindowState> = {},
  pairing: McpPairingState = PAIRING,
): string {
  return renderToStaticMarkup(
    createElement(AiWindowView, {
      view,
      pairing,
      state: { ...INITIAL_AI_WINDOW_STATE, ...change },
      actions,
    }),
  );
}

/** The tag of the switch of the server, which comes first. */
const switchOf = (markup: string) =>
  /<button[^>]*role="switch"[^>]*>/.exec(markup)?.[0];

/** The tag of the switch for pictures and audio. */
const mediaSwitchOf = (markup: string) =>
  [...markup.matchAll(/<button[^>]*role="switch"[^>]*>/g)][1]?.[0];

/** The markup of each element that describes the control with `tag`, in order. */
const describedBy = (markup: string, tag = "") =>
  (/aria-describedby="([^"]*)"/.exec(tag)?.[1] ?? "").split(" ").map((id) => {
    const start = markup.indexOf(` id="${id}"`);
    return markup.slice(start, markup.indexOf("</p>", start));
  });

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
    // The row of the setup and the three rows of HTTP put the label above the value in a narrow window.
    expect(markup.match(/max-\[420px\]:flex-col/g)).toHaveLength(4);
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
      expect(markup).not.toContain(catalog.settings.speech.details.show);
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
      expect(markup).not.toContain(en.settings.speech.details.show);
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

describe("the pairing", () => {
  const CONNECTIONS = [
    {
      id: "00112233445566778899aabb1a2b3c4d",
      client: "Codex",
      connectedAtMs: 1_798_600_000_000,
    },
    {
      id: "00112233445566778899aabb5e6f7a8b",
      client: "",
      connectedAtMs: 1_798_600_000_000,
    },
  ];

  /** The tag of each button that ends the access of a client, in order. */
  const disconnectTagsOf = (markup: string, text: string) =>
    [...markup.matchAll(/<button([^>]*)>([^<]*)<\/button>/g)]
      .filter(([, , content]) => content === text)
      .map(([, tag]) => tag ?? "");

  /** The content of each element that describes the button with `tag`, in order. */
  const descriptionsOf = (markup: string, tag: string) =>
    (/aria-describedby="([^"]*)"/.exec(tag)?.[1] ?? "").split(" ").map((id) => {
      const start = markup.indexOf(` id="${id}"`);
      return markup.slice(markup.indexOf(">", start) + 1, markup.indexOf("</", start));
    });

  it("shows the code with its time and its rules only while the server runs", () => {
    const markup = render(ON);
    const { copyPrompt, rules } = en.aiWindow.pairing;
    for (const text of [CODE, "Expires in 1:30", copyPrompt, rules]) {
      expect(markup).toContain(text);
      expect(render(OFF)).not.toContain(text);
    }
    // A live region would speak the time each second.
    const live = markup.slice(markup.indexOf("aria-live"));
    expect(live).not.toContain("1:30");
    expect(markup.match(/aria-live/g)).toHaveLength(1);
  });

  it("keeps both ways to a new code after the end of the old one", () => {
    const markup = render(ON, {}, { ...PAIRING, code: null, remainingMs: 0 });
    const { copyPrompt, ended, refresh } = en.aiWindow.pairing;
    for (const text of [copyPrompt, ended, refresh]) {
      expect(markup).toContain(text);
    }
    expect(markup).not.toContain(CODE);
    expect(markup).not.toContain('aria-disabled="true"');
  });

  it("names each client as an isolated text that nobody verified", () => {
    const markup = render(ON, {}, { ...PAIRING, connections: CONNECTIONS });
    const { access, disconnect, none, unnamed, unverified } = en.aiWindow.connections;
    expect(markup).toMatch(/<bdi[^>]*>Codex<\/bdi>/);
    expect(markup).toContain(`>${unnamed}</bdi>`);
    expect(markup).toContain(unverified);
    expect(markup.split(access.split("{{")[0] ?? "")).toHaveLength(3);
    expect(markup.split(`>${disconnect}</button>`)).toHaveLength(3);
    expect(markup).not.toContain(none);

    const empty = render(ON);
    expect(empty).toContain(none);
    expect(empty).not.toContain(unverified);
  });

  it("tells two clients with the same name and time apart by the end of the id", () => {
    // The second name tries to look like the id of the first client.
    const names = ["Codex", "Codex ID ending in 1a2b3c4d"];
    const connections = CONNECTIONS.map((connection, index) => ({
      ...connection,
      client: names[index] ?? "",
    }));
    const markup = render(ON, {}, { ...PAIRING, connections });
    const descriptions = disconnectTagsOf(
      markup,
      en.aiWindow.connections.disconnect,
    ).map((tag) => descriptionsOf(markup, tag));
    expect(descriptions.map(([id]) => id)).toEqual([
      "ID ending in 1a2b3c4d",
      "ID ending in 5e6f7a8b",
    ]);
    // The complete id does not show.
    expect(markup).not.toContain(CONNECTIONS[0].id);
  });

  it("keeps a client in the list during its end, with a button that waits", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { disconnect, disconnecting, none } = catalog.aiWindow.connections;
      const [first] = CONNECTIONS;
      const markup = render(
        ON,
        {},
        { ...PAIRING, connections: [first], disconnecting: [first.id] },
      );
      expect(markup).toContain(">Codex</bdi>");
      expect(markup).not.toContain(none);
      expect(disconnectTagsOf(markup, disconnect)).toHaveLength(0);
      const [tag] = disconnectTagsOf(markup, disconnecting);
      expect(tag).toContain('aria-disabled="true"');
      expect(tag).toContain('aria-busy="true"');
      // `disabled` would drop the focus.
      expect(tag).not.toContain(' disabled=""');
    }
  });

  it("names the client that can still have access, also beside the result of a copy", () => {
    const failedDisconnects = [CONNECTIONS[0].id];
    const text = en.aiWindow.failure.disconnect.replace("{{id}}", "1a2b3c4d");
    for (const [change, pairing] of [
      [{ copied: "prompt" }, { ...PAIRING, connections: CONNECTIONS }],
      [{ copyFailure: "clipboard" }, { ...PAIRING, connections: CONNECTIONS }],
      [{}, { ...MCP_PAIRING_OFF, phase: "unavailable" }],
    ] as const) {
      const markup = render(ON, change, { ...pairing, failedDisconnects });
      expect(markup.split(text)).toHaveLength(2);
      expect(markup).toContain('role="alert"');
    }
  });

  it("shows a failure in the row of its client", () => {
    const markup = render(
      ON,
      {},
      {
        ...PAIRING,
        connections: CONNECTIONS,
        failedDisconnects: [CONNECTIONS[1].id],
      },
    );
    const rows = [...markup.matchAll(/<li.*?<\/li>/gs)]
      .map(([row]) => row)
      .filter((row) => row.includes("</bdi>"));
    expect(rows.map((row) => row.includes('role="alert"'))).toEqual([false, true]);
    expect(rows[1]).toContain(
      en.aiWindow.failure.disconnect.replace("{{id}}", "5e6f7a8b"),
    );
  });

  it("describes the copy of the prompt with the rules of the code", () => {
    const { copyPrompt, rules } = en.aiWindow.pairing;
    const markup = render(ON);
    const start = markup.lastIndexOf(
      "<button",
      markup.indexOf(`${copyPrompt}</button>`),
    );
    const tag = markup.slice(start, markup.indexOf(">", start));
    expect(descriptionsOf(markup, tag)).toEqual([rules]);
  });

  it("uses one name for the code and the clients, and tells each rule, in both languages", () => {
    for (const [{ aiWindow }, texts, parts, oldName] of [
      [
        en,
        ["Pairing code", "Paired clients", "No paired clients yet."],
        ["previous one stops working", "once", "two minutes", "read-only", "trust"],
        /connection code/i,
      ],
      [
        zhCN,
        ["配对码", "已配对的客户端", "尚无已配对的客户端。"],
        ["之前的配对码随即失效", "一次", "两分钟", "只读", "信任"],
        /连接码/,
      ],
    ] as const) {
      const { connections, pairing } = aiWindow;
      expect([pairing.title, connections.title, connections.none]).toEqual(texts);
      for (const part of parts) {
        expect(pairing.rules).toContain(part);
      }
      expect(JSON.stringify(aiWindow)).not.toMatch(oldName);
    }
    expect(en.aiWindow.pairing.copyPrompt).toBe("Copy connection prompt");
    expect(zhCN.aiWindow.pairing.copyPrompt).toBe("复制连接提示词");
    expect(en.aiWindow.setup.title).toBe("First-time setup");
    expect(zhCN.aiWindow.setup.title).toBe("首次使用配置");
  });

  it("opens the direct connection when no client can pair", () => {
    const { http, pairing } = en.aiWindow;
    /** The tag of the section with the title of HTTP. */
    const sectionOf = (markup: string) => {
      const start = markup.lastIndexOf("<details", markup.indexOf(http.title));
      return markup.slice(start, markup.indexOf(">", start));
    };
    expect(sectionOf(render(ON))).not.toContain("open");
    const markup = render(ON, {}, { ...MCP_PAIRING_OFF, phase: "unavailable" });
    expect(sectionOf(markup)).toContain(' open=""');
    expect(markup).toContain(pairing.unavailable);
    expect(markup).not.toContain(pairing.copyPrompt);
    expect(markup).toContain(SERVER_URL);
  });

  it("offers the setup at each time, with its own failure", () => {
    const { copyFailure, http, setup } = en.aiWindow;
    for (const view of [OFF, ON]) {
      expect(render(view)).toContain(setup.title);
      expect(render(view)).toContain(setup.copy);
    }
    expect(render(OFF)).not.toContain(http.title);
    expect(render(OFF, { setupFailure: "setupUnavailable" })).toContain(
      copyFailure.setupUnavailable,
    );
  });

  it("gives the AI tool the names of the protocol and the code, in both languages", () => {
    for (const { aiWindow } of [en, zhCN]) {
      for (const part of ["{{code}}", "connect", "connectionId", "get_project"]) {
        expect(aiWindow.pairing.prompt).toContain(part);
      }
      expect(aiWindow.pairing.prompt).not.toMatch(/token|令牌|127\.0\.0\.1/i);
    }
    expect(en.aiWindow.warning.token).toContain("disconnects");
    expect(zhCN.aiWindow.warning.token).toContain("断开");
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
          "关闭服务器再重新开启",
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
    const descriptionsOf = (markup: string) => describedBy(markup, switchOf(markup));
    const { media, status, warning } = en.aiWindow;

    const off = descriptionsOf(render(OFF));
    expect(off).toHaveLength(2);
    expect(off[0]).toContain(status.off);
    expect(off[1]).toContain(warning.privacy);

    // The start also gives the pictures and the audio now.
    const shared = descriptionsOf(render(OFF, { allowsMedia: true }));
    expect(shared).toHaveLength(3);
    expect(shared[2]).toContain(media.warning);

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

describe("the access to pictures and audio", () => {
  /** A server that gives the access. */
  const SHARED: McpStatusView = {
    phase: "ready",
    status: {
      revision: 2,
      running: true,
      url: SERVER_URL,
      busy: false,
      error: null,
      media: true,
    },
  };

  it("is off at first, and warns before the choice, in both languages", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { allow, locked, warning } = catalog.aiWindow.media;
      const markup = render(OFF);
      const tag = mediaSwitchOf(markup);
      expect(tag).toContain('aria-checked="false"');
      expect(tag).not.toContain(' disabled=""');
      expect(markup).toContain(allow);
      const descriptions = describedBy(markup, tag);
      expect(descriptions).toHaveLength(1);
      expect(descriptions[0]).toContain(warning);
      expect(markup).not.toContain(locked);
      expect(mediaSwitchOf(render(OFF, { allowsMedia: true }))).toContain(
        'aria-checked="true"',
      );
    }
  });

  it("shows the access of the server that runs, and not the choice of the window", () => {
    const { locked, warning } = en.aiWindow.media;
    // A window that opens again has the first state.
    const shared = render(SHARED);
    expect(mediaSwitchOf(shared)).toContain('aria-checked="true"');
    expect(shared).toContain(warning);
    expect(shared).toContain(locked);

    const without = render(ON, { allowsMedia: true });
    expect(mediaSwitchOf(without)).toContain('aria-checked="false"');
    expect(without).not.toContain(warning);
    expect(without).toContain(locked);
  });

  it("does not show while the status is unknown, also after a server that gave the access", () => {
    const { media, status, warning } = en.aiWindow;
    expect(mediaSwitchOf(render(SHARED))).toContain('aria-checked="true"');
    for (const phase of ["unreadable", "loading"] as const) {
      // A choice from before the failed read is still in the state.
      for (const allowsMedia of [false, true]) {
        const markup = render({ phase, status: null }, { allowsMedia });
        expect(mediaSwitchOf(markup)).toBeUndefined();
        for (const text of [media.allow, media.warning, media.locked]) {
          expect(markup).not.toContain(text);
        }
        const descriptions = describedBy(markup, switchOf(markup));
        expect(descriptions).toHaveLength(2);
        expect(descriptions[0]).toContain(status[phase]);
        expect(descriptions[1]).toContain(warning.privacy);
      }
    }
  });

  it("cannot change while a server runs or changes", () => {
    const busy: McpStatusView = {
      phase: "ready",
      status: { revision: 1, running: false, url: null, busy: true, error: null },
    };
    for (const markup of [
      render(ON),
      render(SHARED),
      render(SHARED, { action: "disabling" }),
      render(SHARED, { action: "rotating" }),
      render(OFF, { action: "enabling", allowsMedia: true }),
      render(busy),
    ]) {
      expect(mediaSwitchOf(markup)).toContain(' disabled=""');
    }
    // The access that the user just allowed stays in view during the start.
    expect(
      mediaSwitchOf(render(OFF, { action: "enabling", allowsMedia: true })),
    ).toContain('aria-checked="true"');
  });

  it("names the clients, the reach, the provider and the end, in both languages", () => {
    for (const [{ aiWindow }, parts] of [
      [
        en,
        [
          "paired or HTTP client",
          "anywhere in the source files",
          "did not mark",
          "does not ask each time",
          "AI provider",
          "ends when the server stops",
        ],
      ],
      [
        zhCN,
        [
          "已配对或通过 HTTP 连接的客户端",
          "任意位置",
          "未标记的部分",
          "不会逐次征求确认",
          "AI 服务提供商",
          "服务器停止后",
        ],
      ],
    ] as const) {
      for (const part of parts) {
        expect(aiWindow.media.warning).toContain(part);
      }
      // The window has two switches, so "this switch" would name none of them.
      expect(JSON.stringify(aiWindow)).not.toMatch(/turn this o|此开关/i);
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
