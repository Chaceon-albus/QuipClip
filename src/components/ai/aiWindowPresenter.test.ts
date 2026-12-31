import { describe, expect, it } from "vitest";
import { MCP_CLIENT_IDS } from "@/features/mcp/clientConfig";
import { MCP_PAIRING_OFF, type McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import {
  MCP_ERROR_CODES,
  MCP_GRANTS,
  NO_MCP_FOLDERS,
  NO_MCP_GRANTS,
  type McpErrorCode,
  type McpFolders,
  type McpGrants,
} from "@/features/mcp/types";
import { createI18nInstance, en, zhCN } from "@/i18n";
import {
  INITIAL_AI_WINDOW_STATE,
  type AiAction,
  type AiCopyFailure,
} from "./aiWindowController";
import {
  formatCodeTime,
  formatConnectionPrompt,
  isCloseKey,
  presentAiProblem,
  presentAiStatus,
  presentClientLocation,
  presentCodeLine,
  presentDisconnectProblem,
  presentSetupProblem,
  type AiMessage,
  type CloseKeyEvent,
} from "./aiWindowPresenter";

const ALL_GRANTS: McpGrants = {
  media: true,
  control: true,
  edit: true,
  export: true,
  files: true,
  save: true,
  recognize: true,
  render: true,
};

const LOADING: McpStatusView = { phase: "loading", status: null };
const UNREADABLE: McpStatusView = { phase: "unreadable", status: null };
const off = (error: McpErrorCode | null = null, busy = false): McpStatusView => ({
  phase: "ready",
  status: { revision: 1, running: false, url: null, busy, error },
});
const on = (busy = false): McpStatusView => ({
  phase: "ready",
  status: {
    revision: 1,
    running: true,
    url: "http://127.0.0.1:49152/mcp",
    busy,
    error: null,
  },
});
const failed = (failedAction: AiAction) => ({
  ...INITIAL_AI_WINDOW_STATE,
  failedAction,
});
const copyFailed = (copyFailure: AiCopyFailure) => ({
  ...INITIAL_AI_WINDOW_STATE,
  copyFailure,
});
/** The state after a start with each grant and these folders. */
const blocked = (folders: Partial<McpFolders> = {}) => ({
  ...INITIAL_AI_WINDOW_STATE,
  choices: ALL_GRANTS,
  folders: { ...NO_MCP_FOLDERS, ...folders },
  isStartBlocked: true,
});

describe("presentAiStatus", () => {
  it("names each state of the server", () => {
    expect(presentAiStatus(LOADING, null)).toEqual({
      key: "aiWindow.status.loading",
      tone: "off",
    });
    expect(presentAiStatus(UNREADABLE, null).tone).toBe("error");
    expect(presentAiStatus(off(), null)).toEqual({
      key: "aiWindow.status.off",
      tone: "off",
    });
    expect(presentAiStatus(off("stopped"), null)).toEqual({
      key: "aiWindow.status.off",
      tone: "error",
    });
    expect(presentAiStatus(on(), null)).toEqual({
      key: "aiWindow.status.on",
      tone: "on",
    });
  });

  it("names a change that another page started, with a server that is on or off", () => {
    for (const view of [on(true), off(null, true), off("startFailed", true)]) {
      expect(presentAiStatus(view, null)).toEqual({
        key: "aiWindow.status.busy",
        tone: "busy",
      });
    }
  });

  it("names the start and the stop while they run, and not a new token", () => {
    expect(presentAiStatus(off("startFailed"), "enabling").key).toBe(
      "aiWindow.status.starting",
    );
    expect(presentAiStatus(on(), "disabling").key).toBe("aiWindow.status.stopping");
    expect(presentAiStatus(on(), "rotating").key).toBe("aiWindow.status.on");
  });

  it("confirms a new token only for a server that runs and does not change", () => {
    expect(presentAiStatus(on(), null, true)).toEqual({
      key: "aiWindow.status.regenerated",
      tone: "on",
    });
    expect(presentAiStatus(on(true), null, true).key).toBe("aiWindow.status.busy");
    expect(presentAiStatus(on(), "disabling", true).key).toBe(
      "aiWindow.status.stopping",
    );
    expect(presentAiStatus(off("stopped"), null, true).key).toBe("aiWindow.status.off");
  });
});

describe("presentAiProblem", () => {
  it("shows nothing without a problem, during an action, and without a status", () => {
    expect(presentAiProblem(off(), INITIAL_AI_WINDOW_STATE)).toBeNull();
    expect(presentAiProblem(on(), INITIAL_AI_WINDOW_STATE)).toBeNull();
    expect(
      presentAiProblem(off("startFailed"), {
        ...INITIAL_AI_WINDOW_STATE,
        action: "enabling",
      }),
    ).toBeNull();
    // Another page started the server again, and Rust still has the error of the last start.
    expect(
      presentAiProblem(off("startFailed", true), INITIAL_AI_WINDOW_STATE),
    ).toBeNull();
    expect(presentAiProblem(UNREADABLE, failed("enabling"))).toBeNull();
  });

  it("shows the cause of Rust before the action that failed", () => {
    expect(presentAiProblem(off("startFailed"), failed("enabling"))).toEqual({
      key: "aiWindow.error.startFailed",
    });
    expect(presentAiProblem(off("projectUnavailable"), failed("enabling"))).toEqual({
      key: "aiWindow.error.projectUnavailable",
    });
    expect(presentAiProblem(off(), failed("enabling"))?.key).toBe(
      "aiWindow.failure.enable",
    );
  });

  it("drops a message that the state of the server contradicts", () => {
    expect(presentAiProblem(on(), failed("enabling"))).toBeNull();
    expect(presentAiProblem(off(), failed("disabling"))).toBeNull();
    expect(presentAiProblem(off(), failed("rotating"))).toBeNull();
    expect(presentAiProblem(off(), copyFailed("clipboard"))).toBeNull();
  });

  it("asks for one missing folder at a time, before an older error of Rust", () => {
    const input = "/Users/a/In";
    for (const view of [off(), off("stopped")]) {
      expect(presentAiProblem(view, blocked())?.key).toBe(
        "aiWindow.folders.input.missing",
      );
      expect(presentAiProblem(view, blocked({ input }))?.key).toBe(
        "aiWindow.folders.output.missing",
      );
      // Rust refused a folder that the user chose.
      expect(
        presentAiProblem(view, blocked({ input, output: "/Users/a/Out" })),
      ).toEqual({ key: "aiWindow.folders.unavailable" });
    }
    // The user did not press the switch yet, or a server runs.
    expect(presentAiProblem(off(), { ...blocked(), isStartBlocked: false })).toBeNull();
    expect(presentAiProblem(on(), blocked())).toBeNull();
  });

  it("does not ask for another try when no client can pair", () => {
    const state = copyFailed("codeUnavailable");
    expect(presentAiProblem(on(), state)?.key).toBe(
      "aiWindow.copyFailure.codeUnavailable",
    );
    expect(presentAiProblem(on(), state, "unavailable")).toBeNull();
    const other = copyFailed("clipboard");
    expect(presentAiProblem(on(), other, "unavailable")).not.toBeNull();
  });
});

describe("the line of the pairing code", () => {
  const READY: McpPairingState = {
    ...MCP_PAIRING_OFF,
    phase: "ready",
    code: "QC-K7MX-8256-3941",
    remainingMs: 64_200,
  };

  it("counts a started second", () => {
    for (const [remainingMs, text] of [
      [120_000, "2:00"],
      [119_999, "2:00"],
      [64_200, "1:05"],
      [9_000, "0:09"],
      [1, "0:01"],
    ] as const) {
      expect(formatCodeTime(remainingMs)).toBe(text);
    }
  });

  it("tells a code, its end and the wait for one apart", () => {
    expect(presentCodeLine(READY)).toEqual({
      key: "aiWindow.pairing.expires",
      values: { time: "1:05" },
    });
    const ended = { ...READY, code: null, remainingMs: 0 };
    expect(presentCodeLine(ended).key).toBe("aiWindow.pairing.ended");
    for (const waiting of [
      { ...ended, isRefreshing: true },
      { ...ended, phase: "loading" },
      MCP_PAIRING_OFF,
    ] as const) {
      expect(presentCodeLine(waiting).key).toBe("aiWindow.pairing.loading");
    }
  });
});

describe("formatConnectionPrompt", () => {
  const CODE = "QC-K7MX-8256-3941";
  const COMMAND = "/Applications/QuipClip.app/Contents/MacOS/quipclip";

  /** Makes the prompt for a server with `grants` and the path `command`, or null. */
  async function rawPrompter(language: "en" | "zh-CN") {
    const instance = await createI18nInstance({
      initialPreference: language,
      systemLanguages: [],
    });
    const translate = instance.t as (
      key: string,
      options?: Record<string, string>,
    ) => string;
    return (grants: McpGrants, command: string) =>
      formatConnectionPrompt(translate, language, CODE, grants, command);
  }

  /** The same for a path that the prompt can hold. */
  async function prompter(language: "en" | "zh-CN") {
    const promptOf = await rawPrompter(language);
    return (grants: McpGrants, command = COMMAND): string => {
      const prompt = promptOf(grants, command);
      if (prompt === null) {
        throw new Error("The prompt cannot hold the path.");
      }
      return prompt;
    };
  }

  it("is the complete text in Chinese", async () => {
    const text = `请连接我正在使用的 QuipClip 视频编辑器。

**【MCP 服务器配置】**

- 名称：\`quipclip\`
- 传输方式：\`stdio\`
- 可执行文件：\`/Applications/QuipClip.app/Contents/MacOS/quipclip\`
- 启动参数：\`["--mcp-stdio"]\`

请检查当前 AI 工具中是否已有名为 \`quipclip\` 的 MCP 服务器配置。

- 如果尚未配置，请先询问我是否允许添加。经我确认后，请将上述四项信息保存到当前 AI 工具的个人 MCP 配置中，保留其他已有配置。请优先使用当前 AI 工具原生的 MCP 管理功能。
- 如果已有配置，且可执行文件路径与上述路径一致，请直接使用已有配置。
- 如果已有配置，但可执行文件路径与上述路径不同，请先询问我如何处理。在我确认前，请勿修改已有配置或提交配对码。

如果 QuipClip MCP 工具尚未加载，请尝试重新加载 MCP。如果需要重启当前 AI 工具，请告知我。

**【本次连接】**

配对码：\`QC-K7MX-8256-3941\`

配对码仅用于本次配对，请勿将配对码写入配置文件。配对码仅可使用一次，最长有效期为两分钟。生成新的配对码后，旧配对码立即失效。

请使用上述配对码调用 QuipClip MCP 的 \`connect\` 工具。如果配对码已失效，请让我重新复制连接提示词。

**【连接后的操作】**

请使用 \`connect\` 返回的 \`connectionId\` 调用 \`get_project\` 工具，简要介绍当前项目的内容，然后等待我的下一步指示。

本次连接还允许“读取画面和音频”、“控制播放”和“编辑片段”。请仅在我明确要求时使用这些额外权限。`;
    const grants = { ...NO_MCP_GRANTS, media: true, control: true, edit: true };
    expect((await prompter("zh-CN"))(grants)).toBe(text);
  });

  it("is the complete text in English", async () => {
    const text = `Please connect to the QuipClip video editor that I am using.

**MCP server configuration**

- Name: \`quipclip\`
- Transport: \`stdio\`
- Executable: \`/Applications/QuipClip.app/Contents/MacOS/quipclip\`
- Arguments: \`["--mcp-stdio"]\`

Check whether this AI tool already has an MCP server configuration named \`quipclip\`.

- If there is none, first ask me whether you may add it. After I confirm, save the four items above to the personal MCP configuration of this AI tool, and keep all other existing configurations. Prefer the built-in MCP management of this AI tool.
- If there is one and its executable path matches the path above, use the existing configuration as it is.
- If there is one but its executable path is different from the path above, first ask me what to do. Until I confirm, do not change the existing configuration and do not submit the pairing code.

If the QuipClip MCP tools are not loaded yet, try to reload MCP. If this AI tool must restart, tell me.

**This connection**

Pairing code: \`QC-K7MX-8256-3941\`

The pairing code is only for this pairing. Do not write it to a configuration file. It works only once, for up to two minutes. When a new pairing code is made, the old one stops working immediately.

Call the QuipClip MCP tool \`connect\` with this pairing code. If the code no longer works, ask me to copy the connection prompt again.

**After you connect**

Call the \`get_project\` tool with the \`connectionId\` that \`connect\` returned, briefly describe the current project, then wait for my next instruction.

This connection is read-only.`;
    expect((await prompter("en"))(NO_MCP_GRANTS)).toBe(text);
  });

  it("keeps an unusual path as data, in one code span", async () => {
    for (const language of ["en", "zh-CN"] as const) {
      const promptOf = await prompter(language);
      const [before, after, ...rest] = promptOf(NO_MCP_GRANTS).split(`\`${COMMAND}\``);
      expect(rest).toEqual([]);
      for (const [command, span] of [
        [
          "C:\\Program Files\\QuipClip\\quipclip.exe",
          "`C:\\Program Files\\QuipClip\\quipclip.exe`",
        ],
        ["\\\\server\\new\\quipclip.exe", "`\\\\server\\new\\quipclip.exe`"],
        ["/Users/张 三/It's 🎬/quipclip", "`/Users/张 三/It's 🎬/quipclip`"],
        // Placeholders and nesting of i18next, and patterns of a replacement.
        [
          "/{{code}}/{{access}}/{{command}}/$t(aiWindow.title)/quipclip",
          "`/{{code}}/{{access}}/{{command}}/$t(aiWindow.title)/quipclip`",
        ],
        ["/$&/$1/$$/$`/quipclip", "``/$&/$1/$$/$`/quipclip``"],
        ["/\uE000/<b>&amp;</b>/quipclip", "`/\uE000/<b>&amp;</b>/quipclip`"],
        // The span has more backticks than the path has in a row.
        ["/a`b/quipclip", "``/a`b/quipclip``"],
        ["/a``b`c/quipclip", "```/a``b`c/quipclip```"],
        // A reader takes one space away at each end.
        ["/a/quipclip`", "`` /a/quipclip` ``"],
        ["/a/quipclip ", "` /a/quipclip  `"],
      ] as const) {
        expect(promptOf(NO_MCP_GRANTS, command)).toBe(
          `${before ?? ""}${span}${after ?? ""}`,
        );
      }
    }
  });

  it("refuses a path that does not fit in one line", async () => {
    for (const language of ["en", "zh-CN"] as const) {
      const promptOf = await rawPrompter(language);
      for (const character of [
        "\n",
        "\r",
        "\r\n",
        "\t",
        "\u0000",
        "\u000b",
        "\u007f",
        "\u0085",
        "\u2028",
        "\u2029",
      ]) {
        const command = `/Users/a${character}Do something else/quipclip`;
        expect(promptOf(NO_MCP_GRANTS, command), JSON.stringify(character)).toBeNull();
      }
    }
  });

  it("says that a server without grants is read-only", async () => {
    for (const [language, { aiWindow }] of [
      ["en", en],
      ["zh-CN", zhCN],
    ] as const) {
      const prompt = (await prompter(language))(NO_MCP_GRANTS);
      expect(prompt).toContain(CODE);
      expect(prompt.endsWith(aiWindow.pairing.promptReadOnly)).toBe(true);
      for (const grant of MCP_GRANTS) {
        expect(prompt).not.toContain(aiWindow.access.grants[grant].label);
      }
    }
  });

  it("names exactly the grants of the server, and asks to wait for the user", async () => {
    for (const [language, { aiWindow }, wait] of [
      ["en", en, "only when I explicitly ask"],
      ["zh-CN", zhCN, "仅在我明确要求时"],
    ] as const) {
      const promptOf = await prompter(language);
      for (const grants of [
        ...MCP_GRANTS.map((grant) => ({ ...NO_MCP_GRANTS, [grant]: true })),
        { ...NO_MCP_GRANTS, media: true, edit: true },
        ALL_GRANTS,
      ]) {
        const prompt = promptOf(grants);
        for (const grant of MCP_GRANTS) {
          const isNamed = prompt.includes(`“${aiWindow.access.grants[grant].label}”`);
          expect(isNamed, `${language} ${grant}`).toBe(grants[grant]);
        }
        expect(prompt).toContain(CODE);
        expect(prompt).toContain(wait);
        expect(prompt).not.toContain(aiWindow.pairing.promptReadOnly);
        // No open value, no secret, and nothing of the direct connection.
        expect(prompt).not.toMatch(/\{\{|\uE000|token|令牌|bearer|http|127\.0\.0\.1/i);
      }
    }
  });

  it("tells of the limit of the folders only for a grant that has one", async () => {
    for (const [language, { aiWindow }] of [
      ["en", en],
      ["zh-CN", zhCN],
    ] as const) {
      const promptOf = await prompter(language);
      const { promptFolders } = aiWindow.pairing;
      for (const grant of MCP_GRANTS) {
        const prompt = promptOf({ ...NO_MCP_GRANTS, [grant]: true });
        const hasFolder = ["files", "save", "render"].includes(grant);
        expect(prompt.endsWith(`\n\n${promptFolders}`), grant).toBe(hasFolder);
      }
      // The user chose the folders, so the path of QuipClip is the only one in the prompt.
      expect(promptOf(ALL_GRANTS).match(/\/Users|\/Applications/g)).toHaveLength(1);
    }
  });

  it("joins the grants as the language does", async () => {
    const grants = { ...NO_MCP_GRANTS, control: true, edit: true };
    expect((await prompter("en"))(grants)).toContain(
      "This connection also allows “Control playback” and “Edit segments”.",
    );
    expect((await prompter("zh-CN"))(grants)).toContain(
      "本次连接还允许“控制播放”和“编辑片段”。",
    );
  });

  it("has a rule beside its button that tells of the path, in both languages", () => {
    expect(en.aiWindow.pairing.rules).toContain(
      "contains the location of QuipClip on this computer",
    );
    expect(zhCN.aiWindow.pairing.rules).toContain("包含 QuipClip 在本机的位置");
  });
});

describe("the messages of the AI window", () => {
  it("exist in both languages and fill their values", async () => {
    const messages: (AiMessage | null)[] = [
      ...MCP_ERROR_CODES.map((error) =>
        presentAiProblem(off(error), INITIAL_AI_WINDOW_STATE),
      ),
      presentAiProblem(off(), failed("enabling")),
      presentAiProblem(off(), blocked()),
      presentAiProblem(off(), blocked({ input: "/Users/a/In" })),
      presentAiProblem(
        off(),
        blocked({ input: "/Users/a/In", output: "/Users/a/Out" }),
      ),
      presentAiProblem(on(), failed("disabling")),
      presentAiProblem(on(), failed("rotating")),
      presentAiProblem(on(), copyFailed("clipboard")),
      presentAiProblem(on(), copyFailed("tokenUnavailable")),
      presentAiProblem(on(), copyFailed("serverChanged")),
      presentAiProblem(on(), copyFailed("tokenChanged")),
      presentAiProblem(on(), copyFailed("codeUnavailable")),
      presentAiProblem(on(), copyFailed("codeChanged")),
      presentDisconnectProblem("00112233445566778899aabbccddeeff"),
      presentSetupProblem({ setupFailure: "setupUnavailable" }),
      ...MCP_CLIENT_IDS.map(presentClientLocation),
      ...[LOADING, UNREADABLE, off(), on(), on(true)].map((view) =>
        presentAiStatus(view, null),
      ),
      presentAiStatus(on(), null, true),
    ];
    for (const language of ["en", "zh-CN"] as const) {
      const instance = await createI18nInstance({
        initialPreference: language,
        systemLanguages: [],
      });
      const translate = instance.t as (
        key: string,
        options?: Record<string, string>,
      ) => string;
      for (const message of messages) {
        expect(message).not.toBeNull();
        const text = translate(message!.key, message!.values);
        expect(text).not.toBe(message!.key);
        expect(text).not.toContain("{{");
      }
      expect(translate("aiWindow.location.file", { file: "~/.claude.json" })).toContain(
        "~/.claude.json",
      );
    }
  });
});

describe("isCloseKey", () => {
  const press = (change: Partial<CloseKeyEvent> = {}): CloseKeyEvent => ({
    key: "Escape",
    defaultPrevented: false,
    repeat: false,
    isComposing: false,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    shiftKey: false,
    ...change,
  });

  it("is a plain Escape that no menu took", () => {
    expect(isCloseKey(press())).toBe(true);
    for (const change of [
      { key: "Enter" },
      { defaultPrevented: true },
      { repeat: true },
      { isComposing: true },
      { ctrlKey: true },
      { altKey: true },
      { metaKey: true },
      { shiftKey: true },
    ]) {
      expect(isCloseKey(press(change))).toBe(false);
    }
  });
});
