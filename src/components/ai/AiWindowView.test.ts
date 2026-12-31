import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { MCP_CLIENT_FILES, MCP_CLIENT_IDS } from "@/features/mcp/clientConfig";
import { MCP_PAIRING_OFF, type McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import {
  MCP_GRANTS,
  NO_MCP_FOLDERS,
  NO_MCP_GRANTS,
  type McpGrant,
  type McpGrants,
  type McpStatus,
} from "@/features/mcp/types";
import { en, initI18n, zhCN } from "@/i18n";
import { AI_ACCESS_GROUPS, AI_ACCESS_MODES, AI_ACCESS_PRESETS } from "./aiAccessMode";
import type * as AiManualView from "./aiManualView";
import { INITIAL_AI_WINDOW_STATE, type AiWindowState } from "./aiWindowController";
import { AiWindowView } from "./AiWindowView";

// A static render takes no press, so a test sets here what the user selected in the manual setup.
const manual = vi.hoisted(() => ({ selected: null as AiManualView.ManualView | null }));

vi.mock("./aiManualView", async (importOriginal) => {
  const original = await importOriginal<typeof AiManualView>();
  const settleManualView: typeof original.settleManualView = (...args) =>
    manual.selected ?? original.settleManualView(...args);
  return { ...original, settleManualView };
});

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
  setAccessMode: () => {},
  setGrant: () => {},
  chooseFolder: () => Promise.resolve(),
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

const UNAVAILABLE: McpPairingState = { ...MCP_PAIRING_OFF, phase: "unavailable" };

/** The window of a server that no client can pair with, so direct HTTP shows with nothing to select. */
const renderHttp = (view: McpStatusView, change: Partial<AiWindowState> = {}) =>
  render(view, change, UNAVAILABLE);

/**
 * The section of the manual setup: its tag, its content and all that follows it. `summary` is its title
 * in the language of `markup`.
 */
const manualOf = (markup: string, summary: string = en.aiWindow.manual.title) => {
  const start = markup.lastIndexOf("<details", markup.indexOf(`${summary}</summary>`));
  const end = markup.indexOf("</details>", start);
  const section = markup.slice(start, end);
  return {
    start,
    tag: section.slice(0, section.indexOf(">")),
    section,
    after: markup.slice(end),
  };
};

/** The two ways of the manual setup, each with its name and whether it is selected. */
const methodsOf = (markup: string) =>
  [...markup.matchAll(/<button([^>]*role="tab"[^>]*)>([^<]*)<\/button>/g)].map(
    ([, tag, name]) => [name, tag?.includes('aria-selected="true"')],
  );

/** The tag of the switch of the server, which is the only switch. */
const switchOf = (markup: string) =>
  /<button[^>]*role="switch"[^>]*>/.exec(markup)?.[0];

/**
 * The status of the server: the classes of its dot, and the tag and the text of its element. All are
 * empty unless the label, the dot, the text and the switch follow each other in this order.
 */
const statusOf = (markup: string) => {
  const [, dot = "", tag = "", text = ""] =
    /<\/label><\/div><span aria-hidden="true" class="([^"]*)"><\/span><p([^>]*)>([^<]*)<\/p><button[^>]*role="switch"/.exec(
      markup,
    ) ?? [];
  return { dot, tag, text };
};

/** The tags of the radio buttons of the access modes, in the order of `AI_ACCESS_MODES`. */
const modeRadiosOf = (markup: string) =>
  [...markup.matchAll(/<input[^>]*type="radio"[^>]*>/g)].map(([tag]) => tag);

/**
 * The tags of the checkboxes of the grants, in the order of `GROUPED_GRANTS`. The switch of the server
 * also renders a checkbox, for forms. That one is hidden from the user and is not a grant.
 */
const grantBoxesOf = (markup: string) =>
  [...markup.matchAll(/<input[^>]*type="checkbox"[^>]*>/g)]
    .map(([tag]) => tag)
    .filter((tag) => !tag.includes(' aria-hidden="true"'));

const GROUPED_GRANTS = AI_ACCESS_GROUPS.flatMap(({ grants }) => grants);

const isChecked = (tag: string) => tag.includes(' checked=""');

const ALL_GRANTS: McpGrants = AI_ACCESS_PRESETS.full;

/** The text of the free choice, with the count of the grants that are on in `choices`. */
const customDetailOf = (
  choices: McpGrants,
  { aiWindow }: typeof en | typeof zhCN = en,
): string => {
  const selected = MCP_GRANTS.filter((grant) => choices[grant]).length;
  return aiWindow.access.modes.custom.detail
    .replace("{{selected}}", String(selected))
    .replace("{{total}}", String(MCP_GRANTS.length));
};

/** The content of each element with an id in `ids`, in order. It is empty for an id with no element. */
const contentsOf = (markup: string, ids = "") =>
  ids.split(" ").map((id) => {
    const element = new RegExp(`<(\\w+)[^>]* id="${id}"[^>]*>(.*?)</\\1>`, "s");
    return element.exec(markup)?.[2] ?? "";
  });

/** The content of each element that describes the control with `tag`, in order. */
const describedBy = (markup: string, tag = "") =>
  contentsOf(markup, /aria-describedby="([^"]*)"/.exec(tag)?.[1]);

async function showLanguage(language: "en" | "zh-CN"): Promise<void> {
  await initI18n({ storage: null, systemLanguages: [], initialPreference: language });
}

beforeAll(() => showLanguage("en"));
afterAll(() => showLanguage("en"));
afterEach(() => {
  manual.selected = null;
});

describe("AiWindowView", () => {
  it("offers only the switch while the server is off, and names the risk before it starts", () => {
    const markup = render(OFF);
    expect(switchOf(markup)).toContain('aria-checked="false"');
    expect(markup).toContain(en.aiWindow.hint);
    expect(markup).toContain(en.aiWindow.warning.privacy);
    expect(markup).not.toContain(en.aiWindow.copyConfig);
    expect(markup).not.toContain("127.0.0.1");
  });

  it("leaves the height and the scrolling to the window around it", () => {
    for (const view of [OFF, ON]) {
      const tag = /<main[^>]*>/.exec(render(view))?.[0];
      expect(tag).toContain("relative");
      expect(tag).not.toMatch(/h-screen|w-screen|overflow/);
    }
  });

  it("shows the address, the masked token and both warnings in direct HTTP", () => {
    const markup = renderHttp(ON);
    expect(switchOf(markup)).toContain('aria-checked="true"');
    expect(markup).toContain(SERVER_URL);
    expect(renderHttp(on(OTHER_URL))).toContain(OTHER_URL);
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
      renderHttp(ON, { isCopying: true }),
      renderHttp(ON, { action: "rotating" }),
      renderHttp(on(SERVER_URL, true)),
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

    for (const free of [render(ON), renderHttp(ON)]) {
      expect(free).not.toContain('aria-disabled="true"');
      expect(selectOf(free)).toBeDefined();
      expect(selectOf(free)).not.toContain(' disabled=""');
    }

    // The copy for stdio needs no server, so it waits only for another copy.
    const { copy } = en.aiWindow.setup;
    for (const view of [OFF, ON]) {
      const copying = render(view, { isCopying: true });
      expect(buttonOf(copying, copy)).toContain('aria-disabled="true"');
      expect(selectOf(copying)).toContain(' disabled=""');
    }
    const rotating = render(ON, { action: "rotating" });
    expect(buttonOf(rotating, copy)).not.toContain('aria-disabled="true"');
    expect(selectOf(rotating)).toContain(' disabled=""');
  });

  it("shows the dot and a short status between the label and the switch, in both languages", async () => {
    const failed: McpStatusView = {
      phase: "ready",
      status: { revision: 3, running: false, url: null, busy: false, error: "stopped" },
    };
    const offDot = "bg-muted-foreground";
    const busyDot = "bg-info motion-safe:animate-pulse";
    for (const [language, catalog, onText, offText] of [
      ["zh-CN", zhCN, "已开启", "未开启"],
      ["en", en, "On", "Off"],
    ] as const) {
      await showLanguage(language);
      const { busy, loading, starting, stopping } = catalog.aiWindow.status;
      for (const [markup, text, tone, dot] of [
        [render({ phase: "loading", status: null }), loading, "off", offDot],
        [render(OFF), offText, "off", offDot],
        [render(OFF, { action: "enabling" }), starting, "busy", busyDot],
        [render(ON), onText, "on", "bg-success"],
        [render(on(SERVER_URL, true)), busy, "busy", busyDot],
        [render(ON, { action: "disabling" }), stopping, "busy", busyDot],
        [render(failed), offText, "error", "bg-destructive"],
      ] as const) {
        const shown = statusOf(markup);
        expect(shown.text).toBe(text);
        expect(shown.dot, text).toContain(dot);
        expect(shown.tag, text).toContain(`data-tone="${tone}"`);
        // It stays in the row of the switch.
        expect(shown.tag, text).not.toContain("basis-full");
        expect(markup.match(/role="status"/g), text).toHaveLength(1);
      }
    }
  });

  it("puts a long notice below the switch, and keeps the dot beside the switch", () => {
    const { regenerated, unreadable } = en.aiWindow.status;
    for (const [markup, text, tone, dot] of [
      [render(ON, { hasNewToken: true }), regenerated, "on", "bg-success"],
      [
        render({ phase: "unreadable", status: null }),
        unreadable,
        "error",
        "bg-destructive",
      ],
    ] as const) {
      // The element is the one of the short texts, so a screen reader speaks the notice.
      const shown = statusOf(markup);
      expect(shown.text).toBe(text);
      expect(shown.dot).toContain(dot);
      expect(shown.tag).toContain(`data-tone="${tone}"`);
      expect(shown.tag).toMatch(/order-last basis-full/);
      expect(shown.tag).not.toMatch(/nowrap|truncate/);
      expect(markup.match(/role="status"/g)).toHaveLength(1);
      expect(describedBy(markup, switchOf(markup))[0]).toBe(text);
    }
  });

  it("does not cut the address or the name of the AI tool", () => {
    const http = renderHttp(ON);
    expect(/<code[^>]*>/.exec(http)?.[0]).toContain("wrap-break-word");
    expect(/<code[^>]*>/.exec(http)?.[0]).not.toContain("truncate");
    // Each row puts its label above the value in a narrow window. stdio has one row, and HTTP has three.
    for (const [markup, rows] of [
      [render(ON), 1],
      [http, 3],
    ] as const) {
      expect(/<button[^>]*role="combobox"[^>]*>/.exec(markup)?.[0]).toContain(
        "min-w-max",
      );
      expect(markup.match(/max-\[420px\]:flex-col/g)).toHaveLength(rows);
    }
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
    for (const show of [render, renderHttp]) {
      expect(show(ON, { client: "geminiCli" })).toContain("~/.gemini/settings.json");
      expect(show(ON, { client: "generic" })).toContain(en.aiWindow.location.generic);
    }
  });

  it("speaks Chinese", async () => {
    await showLanguage("zh-CN");
    const markup = renderHttp(ON);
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
  });

  it("opens direct HTTP when no client can pair, and only while the server runs", () => {
    const { http, pairing, setup } = en.aiWindow;
    const markup = renderHttp(ON);
    const { tag, section } = manualOf(markup);
    expect(tag).toContain(' open=""');
    expect(methodsOf(markup)).toEqual([
      [setup.title, false],
      [http.title, true],
    ]);
    expect(section).toContain(SERVER_URL);
    expect(section).not.toContain(setup.copy);
    expect(markup).toContain(pairing.unavailable);
    expect(markup).not.toContain(pairing.copyPrompt);

    const off = renderHttp(OFF);
    expect(manualOf(off).tag).not.toContain(" open");
    expect(methodsOf(off)).toEqual(methodsOf(render(OFF)));
  });

  it("asks for the server in direct HTTP only with a status that says it is off", () => {
    const { http } = en.aiWindow;
    manual.selected = { isOpen: true, method: "http", isHttpPreferred: false };
    for (const [view, isKnownOff] of [
      [OFF, true],
      [{ phase: "loading", status: null }, false],
      [{ phase: "unreadable", status: null }, false],
    ] as const) {
      const { section } = manualOf(render(view));
      expect(section, view.phase).toContain(http.hint);
      expect(section.includes(http.off), view.phase).toBe(isKnownOff);
      // The two tabs are the only controls.
      expect(section.match(/<button/g), view.phase).toHaveLength(2);
    }
  });

  it("has one closed section with both ways, and stdio is selected, in both languages", async () => {
    for (const [language, catalog, title, names, copy] of [
      ["zh-CN", zhCN, "手动配置", ["stdio", "HTTP 直连"], "复制 stdio 配置"],
      ["en", en, "Manual setup", ["stdio", "Direct HTTP"], "Copy stdio config"],
    ] as const) {
      await showLanguage(language);
      const { http, manual, pairing, setup, tokenHidden } = catalog.aiWindow;
      expect(manual.title).toBe(title);
      expect(setup.copy).toBe(copy);
      for (const view of [OFF, ON]) {
        const markup = render(view);
        const { start, tag, section } = manualOf(markup, title);
        expect(markup.match(/<details/g)).toHaveLength(1);
        expect(tag).not.toContain(" open");
        expect(start).toBeGreaterThan(markup.indexOf(pairing.copyPrompt));
        expect(/<div[^>]*role="tablist"[^>]*>/.exec(section)?.[0]).toContain(
          `aria-label="${manual.method}"`,
        );
        expect(methodsOf(section)).toEqual([
          [names[0], true],
          [names[1], false],
        ]);
        // Only the selected way is in the page, so there is one menu of the AI tools.
        expect(section).toContain(setup.steps);
        expect(section).toContain(copy);
        expect(markup.match(/role="combobox"/g)).toHaveLength(1);
        for (const text of [http.hint, http.off, tokenHidden, SERVER_URL]) {
          expect(markup).not.toContain(text);
        }
      }
    }
  });

  it("has the complete setup and the risks before the start", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { clients, enable, hint, location, manual, setup, warning } =
        catalog.aiWindow;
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
          for (const text of [enable, hint, warning.privacy]) {
            expect(markup, `${client}, ${view.phase}`).toContain(text);
          }
          const { section } = manualOf(markup, manual.title);
          for (const text of [
            setup.steps,
            `>${clients[client]}</span>`,
            setup.copy,
            place,
          ]) {
            expect(section, `${client}, ${view.phase}`).toContain(text);
          }
        }
      }
    }
  });

  describe("the failure of the copy for stdio", () => {
    const FAILURES = ["clipboard", "setupUnavailable"] as const;
    const { copyFailure, setup } = en.aiWindow;

    it("shows one time below the section, also while the section is closed", () => {
      for (const view of [OFF, ON]) {
        for (const failure of FAILURES) {
          const markup = render(view, { setupFailure: failure });
          const { tag, section, after } = manualOf(markup);
          expect(tag).not.toContain(" open");
          expect(section).not.toContain('role="alert"');
          expect(section).not.toContain(copyFailure[failure]);
          expect(after).toContain('role="alert"');
          expect(after).toContain(copyFailure[failure]);
          expect(markup.match(/role="alert"/g)).toHaveLength(1);
          expect(markup.split(copyFailure[failure])).toHaveLength(2);
        }
      }

      // The failure of another copy has its own place.
      const other = manualOf(render(ON, { copyFailure: "clipboard" }));
      expect(other.section).not.toContain('role="alert"');
      expect(other.after).not.toContain('role="alert"');
    });

    it("never opens or closes the section, so a new try leaves it as the user set it", () => {
      const steps: Partial<AiWindowState>[] = [
        { setupFailure: "clipboard" },
        { setupFailure: null, isCopying: true },
        { setupFailure: null, copied: "setup" },
        { setupFailure: null, client: "geminiCli" },
      ];
      for (const show of [render, renderHttp]) {
        const normal = show(ON);
        for (const step of steps) {
          const markup = show(ON, step);
          expect(manualOf(markup).tag).toBe(manualOf(normal).tag);
          expect(methodsOf(markup)).toEqual(methodsOf(normal));
        }
      }
      expect(manualOf(render(ON, { copied: "setup" })).section).toContain(setup.copy);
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
          // Only a switch by the user ends the access. A project that a client opens keeps it.
          "If you open another project yourself, this access ends",
          "off and on again",
          "copy a new prompt",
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
          "如果您自行打开其他项目，上述访问权限随即失效",
          "关闭服务器再重新开启",
          "复制新提示词",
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

    const { custom, readOnly } = access.modes;
    expect(descriptionsOf(render(OFF))).toEqual([
      status.off,
      warning.privacy,
      readOnly.label,
      readOnly.detail,
      access.scope,
    ]);

    // The start also gives these now, and the user hears of nothing else.
    const choices = { ...NO_MCP_GRANTS, media: true, edit: true };
    const more = descriptionsOf(render(OFF, { choices, isCustom: true }));
    expect(more.slice(2)).toEqual([
      custom.label,
      customDetailOf(choices),
      access.scope,
      access.grants.media.label,
      access.grants.media.detail,
      access.grants.edit.label,
      access.grants.edit.detail,
    ]);

    expect(descriptionsOf(render(ON))).toEqual([status.on]);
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

  it("has one switch and four modes, and read only is selected, in both languages", async () => {
    for (const [language, catalog, names] of [
      ["zh-CN", zhCN, ["只读项目", "辅助剪辑", "全流程", "自定义"]],
      ["en", en, ["Read only", "Assist editing", "Full workflow", "Custom"]],
    ] as const) {
      await showLanguage(language);
      const { active, change, modes, scope, title } = catalog.aiWindow.access;
      expect(AI_ACCESS_MODES.map((mode) => modes[mode].label)).toEqual(names);
      const markup = render(OFF);
      expect(markup.match(/role="switch"/g)).toHaveLength(1);
      const tags = modeRadiosOf(markup);
      expect(tags.map(isChecked)).toEqual([true, false, false, false]);
      for (const [index, name] of names.entries()) {
        expect(tags[index], name).not.toContain(' disabled=""');
        // The label around the radio button names it.
        const label = markup.slice(markup.indexOf(tags[index] ?? "none"));
        expect(label.slice(0, label.indexOf("</label>")), name).toContain(`>${name}<`);
      }
      // One group with one name for the keyboard.
      expect(markup.match(/role="radiogroup"/g)).toHaveLength(1);
      expect(new Set(tags.map((tag) => / name="([^"]*)"/.exec(tag)?.[1])).size).toBe(1);
      expect(grantBoxesOf(markup)).toEqual([]);
      // What is true for each mode shows one time.
      expect(markup.split(scope)).toHaveLength(2);
      expect(markup).toContain(title);
      // Other texts of the window start with the words of this heading.
      expect(markup).not.toContain(`>${active}</h2>`);
      expect(markup).not.toContain(change);
    }
  });

  it("shows only the text of the selected mode, which also describes both controls", async () => {
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { modes, note, scope } = catalog.aiWindow.access;
      for (const [index, mode] of (["readOnly", "assist"] as const).entries()) {
        const choices = AI_ACCESS_PRESETS[mode];
        const markup = render(OFF, { choices });
        const tags = modeRadiosOf(markup);
        expect(tags.findIndex(isChecked)).toBe(index);
        expect(describedBy(markup, tags[index])).toEqual([modes[mode].detail]);
        for (const other of AI_ACCESS_MODES) {
          const detail =
            other === "custom" ? customDetailOf(choices, catalog) : modes[other].detail;
          expect(markup.includes(detail), other).toBe(other === mode);
        }
        expect(describedBy(markup, switchOf(markup)).slice(2), mode).toEqual([
          modes[mode].label,
          modes[mode].detail,
          scope,
          // Recognition can go on after the stop.
          ...(mode === "assist" ? [note] : []),
        ]);
      }
    }
  });

  it("has a checkbox for each grant in the free choice only, in four pairs, in both languages", async () => {
    for (const [language, catalog, headings] of [
      ["zh-CN", zhCN, ["画面与声音", "播放与剪辑", "文件与项目", "导出"]],
      [
        "en",
        en,
        ["Pictures and sound", "Playback and editing", "Files and projects", "Export"],
      ],
    ] as const) {
      await showLanguage(language);
      const { grants } = catalog.aiWindow.access;
      const markup = render(OFF, { isCustom: true });
      const shown = [...markup.matchAll(/<h3[^>]*>([^<]*)<\/h3>/g)];
      expect(shown.map(([, text]) => text)).toEqual(headings);
      expect(markup.match(/role="group"/g)).toHaveLength(4);
      const tags = grantBoxesOf(markup);
      expect(tags).toHaveLength(MCP_GRANTS.length);
      for (const [index, grant] of GROUPED_GRANTS.entries()) {
        const tag = tags[index] ?? "";
        expect(isChecked(tag), grant).toBe(false);
        expect(tag, grant).not.toContain(' disabled=""');
        const id = / id="([^"]*)"/.exec(tag)?.[1] ?? "";
        const label = markup.slice(markup.indexOf(`<label for="${id}"`));
        expect(label.slice(0, label.indexOf("</label>")), grant).toContain(
          `>${grants[grant].label}`,
        );
        expect(describedBy(markup, tag), grant).toEqual([grants[grant].detail]);
      }
      expect(markup.match(/role="switch"/g)).toHaveLength(1);
    }
    for (const choices of Object.values(AI_ACCESS_PRESETS)) {
      expect(grantBoxesOf(render(OFF, { choices }))).toEqual([]);
      // The free choice stays one with the grants of a preset.
      const custom = render(OFF, { choices, isCustom: true });
      expect(modeRadiosOf(custom).map(isChecked)).toEqual([false, false, false, true]);
      expect(grantBoxesOf(custom).map(isChecked)).toEqual(
        GROUPED_GRANTS.map((grant) => choices[grant]),
      );
    }
  });

  it("counts the choices in the text of the free choice, in both languages", async () => {
    const some = { ...NO_MCP_GRANTS, media: true, save: true };
    for (const [language, catalog, counts] of [
      ["zh-CN", zhCN, ["已选 0/8 项", "已选 2/8 项", "已选 8/8 项"]],
      ["en", en, ["selected 0 of 8", "selected 2 of 8", "selected 8 of 8"]],
    ] as const) {
      await showLanguage(language);
      for (const [index, choices] of [NO_MCP_GRANTS, some, ALL_GRANTS].entries()) {
        const markup = render(OFF, { choices, isCustom: true });
        const text = customDetailOf(choices, catalog);
        expect(text).toContain(counts[index]);
        expect(markup.split(text)).toHaveLength(2);
        // The count describes the selected mode and the switch.
        const radio = modeRadiosOf(markup).find(isChecked);
        expect(describedBy(markup, radio)).toEqual([text]);
        expect(describedBy(markup, switchOf(markup))).toContain(text);
      }
    }
  });

  it("shows each choice in its own checkbox", () => {
    for (const grant of MCP_GRANTS) {
      const choices = { ...NO_MCP_GRANTS, [grant]: true };
      const tags = grantBoxesOf(render(OFF, { choices, isCustom: true }));
      expect(tags.map(isChecked)).toEqual(GROUPED_GRANTS.map((item) => item === grant));
    }
  });

  it("describes the switch only with texts that are in the page", () => {
    const modes: Partial<AiWindowState>[] = [
      ...Object.values(AI_ACCESS_PRESETS).map((choices) => ({ choices })),
      { choices: NO_MCP_GRANTS, isCustom: true },
      { choices: ALL_GRANTS, isCustom: true },
      ...MCP_GRANTS.map((grant) => ({
        choices: { ...NO_MCP_GRANTS, [grant]: true },
        isCustom: true,
      })),
    ];
    for (const change of modes) {
      const markup = render(OFF, change);
      expect(describedBy(markup, switchOf(markup))).not.toContain("");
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
        // The modes and their long texts are gone, so the code stays near the top.
        expect(modeRadiosOf(markup)).toEqual([]);
        expect(grantBoxesOf(markup)).toEqual([]);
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
    expect(listedIn(render(running(...MCP_GRANTS)))).toHaveLength(MCP_GRANTS.length);
    for (const phase of ["unreadable", "loading"] as const) {
      // A choice from before the failed read is still in the state.
      for (const choices of [NO_MCP_GRANTS, ALL_GRANTS]) {
        const markup = render({ phase, status: null }, { choices, isCustom: true });
        expect(modeRadiosOf(markup)).toEqual([]);
        expect(grantBoxesOf(markup)).toEqual([]);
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
        expect(descriptions[0]).toBe(status[phase]);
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
    const starting = render(OFF, {
      action: "enabling",
      choices: ALL_GRANTS,
      isCustom: true,
    });
    for (const [markup, checked] of [
      [starting, true],
      [render(busy, { isCustom: true }), false],
    ] as const) {
      const radios = modeRadiosOf(markup);
      const boxes = grantBoxesOf(markup);
      expect(radios).toHaveLength(AI_ACCESS_MODES.length);
      expect(boxes).toHaveLength(MCP_GRANTS.length);
      for (const tag of [...radios, ...boxes]) {
        expect(tag).toContain(' disabled=""');
      }
      expect(boxes.map(isChecked)).toEqual(boxes.map(() => checked));
    }
    for (const action of ["disabling", "rotating"] as const) {
      const markup = render(running("edit"), { action });
      expect(modeRadiosOf(markup)).toEqual([]);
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
          files: [
            "import",
            "input folder and its subfolders",
            "all their source files",
            "All clients keep their access",
            "what any client opens",
            "never replaced",
          ],
          save: ["new file", "output folder", "locations of the source files"],
          recognize: [
            "on this computer",
            "whole source file",
            "even outside marked segments",
            "long time",
            "read the subtitles",
            "of the entire file",
          ],
          render: [
            "list your export presets",
            "settings",
            "cancel",
            "new files",
            "output folder",
            "without you",
            "can contain pictures and sound",
            `“${en.aiWindow.access.grants.media.label}” is off`,
          ],
          note: ["never replace existing files", "continue after the server stops"],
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
          files: [
            "导入",
            "输入文件夹及其子文件夹",
            "所有源文件",
            "所有客户端的访问权限保持有效",
            "任一客户端打开的内容",
            "不会替换未保存的项目",
          ],
          save: ["新文件", "输出文件夹", "源文件在本机的位置"],
          recognize: [
            "本机",
            "整个源文件",
            "包括已标记片段以外的部分",
            "较长时间",
            "读取生成的字幕",
            "字幕全文",
          ],
          render: [
            "列出您的导出预设",
            "导出设置",
            "取消",
            "新文件",
            "输出文件夹",
            "无需您操作",
            `即使未允许“${zhCN.aiWindow.access.grants.media.label}”`,
            "可能包含画面和声音",
          ],
          note: ["不会替换已有文件", "服务器停止后", "继续运行"],
        },
      ],
    ] as const) {
      const { grants, note, scope } = aiWindow.access;
      for (const part of texts.scope) {
        expect(scope).toContain(part);
      }
      for (const part of texts.note) {
        expect(note).toContain(part);
      }
      for (const grant of MCP_GRANTS) {
        for (const part of texts[grant]) {
          expect(grants[grant].detail.toLowerCase()).toContain(part.toLowerCase());
        }
      }
      const labels = MCP_GRANTS.map((grant) => grants[grant].label);
      expect(new Set(labels).size).toBe(MCP_GRANTS.length);
      // No text is beside the switch of the server, so "this switch" would be unclear.
      expect(JSON.stringify(aiWindow)).not.toMatch(/turn this o|此开关/i);
      // The clients of one server can have more than the read, so no fixed text says "read-only".
      expect(aiWindow.connections.access).not.toMatch(/read-only|只读/i);
      expect(aiWindow.pairing.rules).not.toMatch(/read-only|只读/i);
    }
  });

  it("tells the reach and the risk of each preset, in both languages", () => {
    for (const [{ aiWindow }, texts] of [
      [
        en,
        {
          readOnly: [
            "timeline, subtitles and waveforms",
            "cannot read pictures or audio, or change the project",
          ],
          shared: [
            "pictures and audio from entire source files",
            "unmarked parts",
            "AI provider",
            "control playback",
            "edit segments",
            "recognize speech in entire files on this computer",
          ],
          assist: ["export dialog", "only you can choose the destination and start"],
          full: [
            "Without your confirmation",
            "browse and open files in the input folder",
            "read your export presets",
            "save projects and exports in the output folder",
            "Every client can read what any client opens",
            "Saved projects contain the local paths of the source files",
          ],
        },
      ],
      [
        zhCN,
        {
          readOnly: ["时间轴、字幕和波形", "不能读取画面和音频", "不能修改项目"],
          shared: [
            "整个源文件的画面和音频",
            "未标记部分",
            "AI 服务提供商",
            "控制播放",
            "编辑片段",
            "在本机识别整个源文件的语音",
          ],
          assist: ["导出对话框", "由您选择保存位置并开始导出"],
          full: [
            "无需您确认",
            "浏览并打开输入文件夹中的媒体和项目",
            "读取导出预设",
            "在输出文件夹中保存项目和导出文件",
            "所有客户端都能读取任一客户端打开的内容",
            "项目文件包含源文件的本机路径",
          ],
        },
      ],
    ] as const) {
      const { assist, full, readOnly } = aiWindow.access.modes;
      for (const [detail, parts] of [
        [readOnly.detail, texts.readOnly],
        [assist.detail, [...texts.shared, ...texts.assist]],
        [full.detail, [...texts.shared, ...texts.full]],
      ] as const) {
        for (const part of parts) {
          expect(detail).toContain(part);
        }
      }
    }
  });
});

describe("the folders of the access", () => {
  const FOLDERS = { input: "/Users/a/My  Clips", output: "/Users/a/Out" };
  const FILES = { ...NO_MCP_GRANTS, files: true };
  const RENDER = { ...NO_MCP_GRANTS, render: true };
  const BOTH = { ...NO_MCP_GRANTS, files: true, render: true };

  /** The tag of the button of each folder, with the texts that name it and the text that describes it. */
  const foldersOf = (markup: string) =>
    [...markup.matchAll(/<button[^>]*aria-labelledby="([^"]*)"[^>]*>/g)].map(
      ([tag, ids]) => ({
        tag,
        name: contentsOf(markup, ids),
        path: describedBy(markup, tag),
      }),
    );

  it("asks only for the folders that a choice needs, and shows the complete path", () => {
    const { choose, input, none, output } = en.aiWindow.folders;
    const cases: readonly (readonly [McpGrants, readonly string[]])[] = [
      [AI_ACCESS_PRESETS.readOnly, []],
      [AI_ACCESS_PRESETS.assist, []],
      [AI_ACCESS_PRESETS.full, [input.label, output.label]],
      [{ ...NO_MCP_GRANTS, recognize: true, export: true }, []],
      [FILES, [input.label]],
      [{ ...RENDER, save: true }, [output.label]],
      [BOTH, [input.label, output.label]],
    ];
    for (const [choices, names] of cases) {
      const rows = foldersOf(render(OFF, { choices }));
      expect(rows.map(({ name }) => name)).toEqual(names.map((name) => [choose, name]));
      expect(rows.map(({ path }) => path)).toEqual(names.map(() => [none]));
    }

    const markup = render(OFF, { choices: BOTH, folders: FOLDERS });
    expect(foldersOf(markup).map(({ path }) => path)).toEqual([
      [FOLDERS.input],
      [FOLDERS.output],
    ]);
    // A long path wraps, and no part of it is cut.
    const path = /<p[^>]*>\/Users\/a\/Out<\/p>/.exec(markup)?.[0];
    expect(path).toContain("min-w-0");
    expect(path).toContain("wrap-break-word");
    expect(path).not.toContain("truncate");
    // The folder of a choice that is off does not show.
    expect(render(OFF, { choices: FILES, folders: FOLDERS })).not.toContain(
      FOLDERS.output,
    );
    // The folders of an older mode do not show, and the switch does not name them.
    const { assist, readOnly } = AI_ACCESS_PRESETS;
    for (const choices of [readOnly, assist]) {
      const other = render(OFF, { choices, folders: FOLDERS });
      expect(other).not.toContain(FOLDERS.input);
      expect(other).not.toContain(FOLDERS.output);
    }
  });

  it("stay beside the full mode after a start that Rust refused", () => {
    const refused: McpStatusView = {
      phase: "ready",
      status: {
        revision: 3,
        running: false,
        url: null,
        busy: false,
        error: "projectUnavailable",
      },
    };
    const markup = render(refused, {
      choices: ALL_GRANTS,
      folders: FOLDERS,
      failedAction: "enabling",
    });
    expect(modeRadiosOf(markup).map(isChecked)).toEqual([false, false, true, false]);
    expect(foldersOf(markup).map(({ path }) => path)).toEqual([
      [FOLDERS.input],
      [FOLDERS.output],
    ]);
  });

  it("have an alert when a start has no folder, which hides the text of an older error", async () => {
    const detail = "Address already in use (os error 48)";
    const failed: McpStatusView = {
      phase: "ready",
      status: {
        revision: 3,
        running: false,
        url: null,
        busy: false,
        error: "startFailed",
        detail,
      },
    };
    for (const [language, catalog] of [
      ["zh-CN", zhCN],
      ["en", en],
    ] as const) {
      await showLanguage(language);
      const { input, output } = catalog.aiWindow.folders;
      for (const [folders, missing] of [
        [NO_MCP_FOLDERS, input.missing],
        [{ ...FOLDERS, output: null }, output.missing],
      ] as const) {
        const markup = render(failed, { choices: BOTH, folders, isStartBlocked: true });
        expect(foldersOf(markup)).toHaveLength(2);
        expect(markup.match(/role="alert"/g)).toHaveLength(1);
        expect(markup).toContain(missing);
        expect(markup).not.toContain(detail);
      }
    }
  });

  it("are named with each choice and limit at the switch of the server", () => {
    const { access, folders } = en.aiWindow;
    const { grants, modes, note, scope } = access;
    const consentOf = (change: Partial<AiWindowState>) => {
      const markup = render(OFF, change);
      return describedBy(markup, switchOf(markup)).slice(2);
    };
    // The text of the preset stands for its grants.
    expect(consentOf({ choices: ALL_GRANTS, folders: FOLDERS })).toEqual([
      modes.full.label,
      modes.full.detail,
      scope,
      folders.input.label,
      FOLDERS.input,
      folders.output.label,
      FOLDERS.output,
      note,
    ]);
    const customOf = (choices: McpGrants) => [
      modes.custom.label,
      customDetailOf(choices),
      scope,
    ];
    expect(consentOf({ choices: BOTH, folders: FOLDERS })).toEqual([
      ...customOf(BOTH),
      grants.files.label,
      grants.files.detail,
      grants.render.label,
      grants.render.detail,
      folders.input.label,
      FOLDERS.input,
      folders.output.label,
      FOLDERS.output,
      note,
    ]);
    expect(consentOf({ choices: FILES })).toEqual([
      ...customOf(FILES),
      grants.files.label,
      grants.files.detail,
      folders.input.label,
      folders.none,
      note,
    ]);
    // Recognition needs no folder.
    const recognize = { ...NO_MCP_GRANTS, recognize: true };
    expect(consentOf({ choices: recognize })).toEqual([
      ...customOf(recognize),
      grants.recognize.label,
      grants.recognize.detail,
      note,
    ]);
  });

  it("locks both buttons while a dialog is open and during the start, and keeps their focus", () => {
    for (const [change, busy] of [
      [{ choosingFolder: "input" }, ["true", "false"]],
      [{ action: "enabling" }, ["false", "false"]],
    ] as const) {
      const rows = foldersOf(
        render(OFF, { choices: BOTH, folders: FOLDERS, ...change }),
      );
      expect(rows).toHaveLength(2);
      for (const [index, { tag }] of rows.entries()) {
        expect(tag).toContain('aria-disabled="true"');
        expect(tag).not.toContain(' disabled=""');
        expect(tag).toContain(`aria-busy="${busy[index] ?? ""}"`);
      }
    }
    const free = foldersOf(render(OFF, { choices: BOTH }));
    expect(free.some(({ tag }) => tag.includes('aria-disabled="true"'))).toBe(false);
  });

  it("says that the dialog did not open, beside its folder", () => {
    const { failed } = en.aiWindow.folders;
    const markup = render(OFF, { choices: BOTH, folderFailure: "output" });
    expect(markup.split(failed)).toHaveLength(2);
    expect(markup.indexOf(failed)).toBeGreaterThan(
      markup.indexOf(`>${en.aiWindow.folders.output.label}<`),
    );
    expect(render(OFF, { choices: BOTH })).not.toContain(failed);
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
