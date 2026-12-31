import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MCP_CLIENT_FILES, MCP_CLIENT_IDS } from "@/features/mcp/clientConfig";
import { MCP_PAIRING_OFF, type McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import {
  MCP_GRANTS,
  NO_MCP_GRANTS,
  type McpGrant,
  type McpGrants,
  type McpStatus,
} from "@/features/mcp/types";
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
  setGrant: () => {},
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

/** The tags of the switches of the grants, in the order of `MCP_GRANTS`. */
const grantSwitchesOf = (markup: string) =>
  [...markup.matchAll(/<button[^>]*role="switch"[^>]*>/g)].slice(1).map(([tag]) => tag);

const ALL_GRANTS: McpGrants = { media: true, control: true, edit: true, export: true };

/**
 * The content of each element that describes the control with `tag`, in order. It is empty for an id that
 * no element has.
 */
const describedBy = (markup: string, tag = "") =>
  (/aria-describedby="([^"]*)"/.exec(tag)?.[1] ?? "").split(" ").map((id) => {
    const element = new RegExp(`<(\\w+)[^>]* id="${id}"[^>]*>(.*?)</\\1>`, "s");
    return element.exec(markup)?.[2] ?? "";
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

  it("uses one name for the code and the clients, and tells each rule, in both languages", () => {
    for (const [{ aiWindow }, texts, parts, oldName] of [
      [
        en,
        ["Pairing code", "Paired clients", "No paired clients yet."],
        [
          "previous one stops working",
          "once",
          "two minutes",
          "access shown above",
          "without asking you again",
          "trust",
        ],
        /connection code/i,
      ],
      [
        zhCN,
        ["配对码", "已配对的客户端", "尚无已配对的客户端。"],
        [
          "之前的配对码随即失效",
          "一次",
          "两分钟",
          "上方列出的权限",
          "不会再次征求确认",
          "信任",
        ],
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

  it("shows the complete setup and the risks before the start, with nothing to open first", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { clients, enable, hint, location, setup, warning } = catalog.aiWindow;
      for (const client of MCP_CLIENT_IDS) {
        const place =
          MCP_CLIENT_FILES[client] ??
          (client === "vsCode" ? location.vsCode : location.generic);
        for (const view of [
          OFF,
          { phase: "loading", status: null },
          { phase: "unreadable", status: null },
        ] as const) {
          const markup = render(view, { client });
          expect(markup).not.toContain("<details");
          for (const text of [
            enable,
            hint,
            `>${setup.title}</h2>`,
            setup.steps,
            `>${clients[client]}</span>`,
            setup.copy,
            place,
            warning.privacy,
          ]) {
            expect(markup, `${client}, ${view.phase}`).toContain(text);
          }
          expect(markup.match(/role="combobox"/g)).toHaveLength(1);
        }
      }
      // The start keeps the layout until the server runs.
      expect(render(OFF, { action: "enabling" })).not.toContain("<details");
    }
  });

  it("puts the setup behind its title below the code while the server runs", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { pairing, setup } = catalog.aiWindow;
      const markup = render(ON);
      const start = markup.lastIndexOf("<details", markup.indexOf(setup.title));
      expect(start).toBeGreaterThan(markup.indexOf(pairing.copyPrompt));
      expect(markup.slice(start, markup.indexOf(">", start))).not.toContain(" open");
      const section = markup.slice(start, markup.indexOf("</details>", start));
      for (const text of [setup.title, setup.steps, setup.copy, 'role="combobox"']) {
        expect(section).toContain(text);
      }
      // The setup shows one time.
      expect(markup.split(setup.steps)).toHaveLength(2);
    }
  });

  describe("the failure of the setup", () => {
    const FAILURES = ["clipboard", "setupUnavailable"] as const;
    const { copyFailure, setup } = en.aiWindow;

    /** The closed section of the setup, and what is between it and the next section. */
    const partsOf = (markup: string) => {
      const start = markup.lastIndexOf("<details", markup.indexOf(setup.title));
      const end = markup.indexOf("</details>", start);
      const section = markup.slice(start, end);
      return {
        tag: section.slice(0, section.indexOf(">")),
        section,
        after: markup.slice(end, markup.indexOf("<details", end)),
      };
    };

    it("shows one time below the closed section while the server runs", () => {
      // A copy from before the start can end after it, and the section is closed then.
      for (const failure of FAILURES) {
        const markup = render(ON, { setupFailure: failure });
        const { tag, section, after } = partsOf(markup);
        expect(tag).not.toContain(" open");
        expect(section).not.toContain('role="alert"');
        expect(section).not.toContain(copyFailure[failure]);
        expect(after).toContain('role="alert"');
        expect(after).toContain(copyFailure[failure]);
        expect(markup.match(/role="alert"/g)).toHaveLength(1);
        expect(markup.split(copyFailure[failure])).toHaveLength(2);
      }

      // The failure of another copy has its own place.
      const other = partsOf(render(ON, { copyFailure: "clipboard" }));
      expect(other.section).not.toContain('role="alert"');
      expect(other.after).not.toContain('role="alert"');
    });

    it("never opens or closes the section, so a new try leaves it as the user set it", () => {
      // React writes `open` only when its value changes.
      const normal = partsOf(render(ON));
      expect(normal.tag).not.toContain(" open");
      const steps: Partial<AiWindowState>[] = [
        { setupFailure: "clipboard" },
        { setupFailure: null, isCopying: true },
        { setupFailure: null, copied: "setup" },
        { setupFailure: null, client: "geminiCli" },
      ];
      for (const step of steps) {
        const { tag, section } = partsOf(render(ON, step));
        expect(tag).toBe(normal.tag);
        for (const text of [setup.steps, setup.copy, 'role="combobox"']) {
          expect(section).toContain(text);
        }
      }
    });

    it("shows one time in the section, which is in full view, while the server is off", () => {
      for (const failure of FAILURES) {
        const markup = render(OFF, { setupFailure: failure });
        expect(markup).not.toContain("<details");
        const start = markup.lastIndexOf(
          "<section",
          markup.indexOf(`>${setup.title}</h2>`),
        );
        const section = markup.slice(start, markup.indexOf("</section>", start));
        expect(section).toContain('role="alert"');
        expect(section).toContain(copyFailure[failure]);
        expect(markup.match(/role="alert"/g)).toHaveLength(1);
        expect(markup.split(copyFailure[failure])).toHaveLength(2);
      }
    });
  });

  it("gives the AI tool the names of the protocol and the code, in both languages", () => {
    for (const { aiWindow } of [en, zhCN]) {
      for (const part of [
        "{{code}}",
        "connect",
        "connectionId",
        "get_project",
        "{{access}}",
      ]) {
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
          "read-only unless you allow more before the server starts",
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
          "除非在服务器启动前允许更多权限，否则仅限读取",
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
    const { access, status, warning } = en.aiWindow;

    const off = descriptionsOf(render(OFF));
    expect(off).toHaveLength(2);
    expect(off[0]).toContain(status.off);
    expect(off[1]).toContain(warning.privacy);

    // The start also gives these now, and the user hears of nothing else.
    const choices = { ...NO_MCP_GRANTS, media: true, edit: true };
    const more = descriptionsOf(render(OFF, { choices }));
    expect(more.slice(2)).toEqual([
      access.scope,
      access.grants.media.label,
      access.grants.media.detail,
      access.grants.edit.label,
      access.grants.edit.detail,
    ]);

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

describe("the access of the AI tools", () => {
  /** A server that gives `grants` and no others. */
  const running = (...grants: McpGrant[]): McpStatusView => {
    const given: Partial<Record<McpGrant, true>> = {};
    for (const grant of grants) {
      given[grant] = true;
    }
    return {
      phase: "ready",
      status: {
        revision: 2,
        running: true,
        url: SERVER_URL,
        busy: false,
        error: null,
        ...given,
      },
    };
  };

  /** The grants in the list of a server that runs. */
  const listedIn = (markup: string) =>
    [...markup.matchAll(/ data-grant="([^"]*)"/g)].map(([, grant]) => grant);

  it("has four switches that are off, each with its name and its risk, in both languages", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { active, change, grants, scope, title } = catalog.aiWindow.access;
      const markup = render(OFF);
      const tags = grantSwitchesOf(markup);
      expect(tags).toHaveLength(MCP_GRANTS.length);
      for (const [index, grant] of MCP_GRANTS.entries()) {
        const tag = tags[index] ?? "";
        expect(tag, grant).toContain('aria-checked="false"');
        expect(tag, grant).not.toContain(' disabled=""');
        const id = / id="([^"]*)"/.exec(tag)?.[1] ?? "";
        const label = markup.slice(markup.indexOf(`<label for="${id}"`));
        expect(label.slice(0, label.indexOf("</label>")), grant).toContain(
          `>${grants[grant].label}`,
        );
        const descriptions = describedBy(markup, tag);
        expect(descriptions).toHaveLength(1);
        expect(descriptions[0]).toContain(grants[grant].detail);
      }
      // What is true for each switch shows one time.
      expect(markup.split(scope)).toHaveLength(2);
      expect(markup).toContain(title);
      expect(markup).toContain('role="group"');
      // Other texts of the window start with the words of this heading.
      expect(markup).not.toContain(`>${active}</h2>`);
      expect(markup).not.toContain(change);
    }
  });

  it("shows each choice in its own switch", () => {
    for (const grant of MCP_GRANTS) {
      const choices = { ...NO_MCP_GRANTS, [grant]: true };
      const tags = grantSwitchesOf(render(OFF, { choices }));
      expect(tags.map((tag) => tag.includes('aria-checked="true"'))).toEqual(
        MCP_GRANTS.map((item) => item === grant),
      );
    }
  });

  it("names each choice before its risk at the switch of the server, in both languages", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { grants, scope } = catalog.aiWindow.access;
      for (const grant of MCP_GRANTS) {
        const markup = render(OFF, { choices: { ...NO_MCP_GRANTS, [grant]: true } });
        // The status and the privacy come first.
        expect(describedBy(markup, switchOf(markup)).slice(2), grant).toEqual([
          scope,
          grants[grant].label,
          grants[grant].detail,
        ]);
      }
    }
  });

  it("describes the copy of the prompt with the access of the server and the rules, in both languages", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { access, pairing } = catalog.aiWindow;
      for (const given of [[], ["edit"], [...MCP_GRANTS]] as McpGrant[][]) {
        // The choices of the window can differ from the access of the server.
        for (const choices of [NO_MCP_GRANTS, ALL_GRANTS]) {
          const markup = render(running(...given), { choices });
          const start = markup.lastIndexOf(
            "<button",
            markup.indexOf(`${pairing.copyPrompt}</button>`),
          );
          const tag = markup.slice(start, markup.indexOf(">", start));
          const [list = "", ...others] = describedBy(markup, tag);
          const items = [...list.matchAll(/<li[^>]*>([^<]*)<\/li>/g)];
          expect(items.map(([, text]) => text)).toEqual([
            access.project,
            ...given.map((grant) => access.grants[grant].label),
          ]);
          expect(others).toEqual([pairing.rules]);
        }
      }
    }
  });

  it("lists the access of the server that runs, and not the choices of the window", () => {
    const { active, change, grants, project, scope } = en.aiWindow.access;
    for (const given of [
      [],
      ...MCP_GRANTS.map((grant) => [grant]),
      [...MCP_GRANTS],
    ] as McpGrant[][]) {
      // A window that opens again has the first state.
      for (const choices of [NO_MCP_GRANTS, ALL_GRANTS]) {
        const markup = render(running(...given), { choices });
        expect(listedIn(markup)).toEqual(given);
        expect(markup).toContain(`>${active}</h2>`);
        expect(markup).toContain(project);
        expect(markup.split(change)).toHaveLength(2);
        // The switches and their long texts are gone, so the code stays near the top.
        expect(grantSwitchesOf(markup)).toEqual([]);
        expect(markup).not.toContain(scope);
        for (const grant of MCP_GRANTS) {
          expect(markup).not.toContain(grants[grant].detail);
        }
        expect(markup.indexOf(change)).toBeLessThan(markup.indexOf(CODE));
      }
    }
  });

  it("does not show while the status is unknown, also after a server that gave the access", () => {
    const { access, status, warning } = en.aiWindow;
    expect(listedIn(render(running(...MCP_GRANTS)))).toHaveLength(4);
    for (const phase of ["unreadable", "loading"] as const) {
      // A choice from before the failed read is still in the state.
      for (const choices of [NO_MCP_GRANTS, ALL_GRANTS]) {
        const markup = render({ phase, status: null }, { choices });
        expect(grantSwitchesOf(markup)).toEqual([]);
        expect(listedIn(markup)).toEqual([]);
        for (const text of [
          access.title,
          access.scope,
          `>${access.active}</h2>`,
          access.change,
        ]) {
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
    // The access that the user just allowed stays in view during the start.
    const starting = render(OFF, { action: "enabling", choices: ALL_GRANTS });
    for (const [markup, checked] of [
      [starting, "true"],
      [render(busy), "false"],
    ] as const) {
      const tags = grantSwitchesOf(markup);
      expect(tags).toHaveLength(MCP_GRANTS.length);
      for (const tag of tags) {
        expect(tag).toContain(' disabled=""');
        expect(tag).toContain(`aria-checked="${checked}"`);
      }
    }
    for (const action of ["disabling", "rotating"] as const) {
      const markup = render(running("edit"), { action });
      expect(grantSwitchesOf(markup)).toEqual([]);
      expect(listedIn(markup)).toEqual(["edit"]);
    }
  });

  it("names the clients, the reach, the provider, the limits and the end, in both languages", () => {
    for (const [{ aiWindow }, texts] of [
      [
        en,
        {
          scope: ["paired or HTTP client", "until the server stops", "does not ask"],
          media: ["Anywhere in the source files", "did not mark", "AI provider"],
          control: ["Play", "pause", "seek", "select", "does not edit the project"],
          edit: ["delete", "current project", "source files do not change"],
          export: ["Only you can choose", "destination", "start the export"],
        },
      ],
      [
        zhCN,
        {
          scope: ["已配对或通过 HTTP 连接的客户端", "服务器停止后", "不会逐次征求确认"],
          media: ["任意位置", "未标记的部分", "AI 服务提供商"],
          control: ["播放", "暂停", "跳转", "选择", "不会修改项目"],
          edit: ["删除", "当前项目", "源文件不会改变"],
          export: ["由您选择", "保存位置", "由您开始导出"],
        },
      ],
    ] as const) {
      const { grants, scope } = aiWindow.access;
      for (const part of texts.scope) {
        expect(scope).toContain(part);
      }
      for (const grant of MCP_GRANTS) {
        for (const part of texts[grant]) {
          expect(grants[grant].detail.toLowerCase()).toContain(part.toLowerCase());
        }
      }
      const labels = MCP_GRANTS.map((grant) => grants[grant].label);
      expect(new Set(labels).size).toBe(MCP_GRANTS.length);
      // The window has more than one switch, so "this switch" would name none of them.
      expect(JSON.stringify(aiWindow)).not.toMatch(/turn this o|此开关/i);
      // The clients of one server can have more than the read, so no fixed text says "read-only".
      expect(aiWindow.connections.access).not.toMatch(/read-only|只读/i);
      expect(aiWindow.pairing.rules).not.toMatch(/read-only|只读/i);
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
