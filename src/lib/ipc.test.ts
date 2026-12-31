import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import {
  BACKEND_COMMANDS,
  BACKEND_EVENTS,
  listenInCurrentWindow,
  listenWindowEvent,
  startEventListener,
  type EventSubscribe,
  type ListenFn,
  type UnlistenFn,
} from "./ipc";

// The listen of the current window. The fake records the event name and keeps the handler.
const webviewWindow = vi.hoisted(() => ({
  listen: vi.fn((_event: string, _handler: (event: { payload: unknown }) => void) =>
    Promise.resolve(() => {}),
  ),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => webviewWindow,
}));

/**
 * Reads the leaf names registered with `tauri::generate_handler!` out of the Rust source.
 *
 * Every value of `BACKEND_COMMANDS` and its Rust registration are two independent hand-written
 * copies of the same string, and until this test existed nothing compared them. Most commands
 * fail loudly when they drift, because the caller surfaces the rejection, but
 * `read_source_revision` does not: `sourceRevisionStillMatches` treats every read failure as
 * "no mismatch observed", which is correct for a deleted file or a share that stopped
 * answering, and makes an unknown command indistinguishable from an unchanged file. A rename on
 * the Rust side alone would switch the whole replacement warning off with no failing test and
 * no user-visible symptom (ADR 010).
 */
const GENERATE_HANDLER_PATTERN =
  /\.invoke_handler\(tauri::generate_handler!\[([\s\S]*?)\]\)/;

function readRustRegisteredCommands(): string[] {
  const source = readFileSync(
    fileURLToPath(new URL("../../src-tauri/src/lib.rs", import.meta.url)),
    "utf8",
  );

  const invocation = GENERATE_HANDLER_PATTERN.exec(source);
  expect(invocation).not.toBeNull();

  // Each entry is a module path such as `commands::media::read_source_revision`; the command
  // name is its last segment.
  const paths = invocation![1].matchAll(
    /^\s*(?:[a-z_][a-z0-9_]*::)+([a-z_][a-z0-9_]*)\s*,?\s*$/gm,
  );
  return Array.from(paths, (match) => match[1]);
}

describe("Backend command parity", () => {
  it("registers every BACKEND_COMMANDS name in the Rust invoke handler", () => {
    const registered = readRustRegisteredCommands();

    // Guards the parse itself: a moved lib.rs or a reformatted handler list would otherwise
    // read as an empty registration and pass the comparison below.
    expect(registered.length).toBeGreaterThan(8);
    expect(new Set(registered).size).toBe(registered.length);

    const missing = Object.values(BACKEND_COMMANDS).filter(
      (command) => !registered.includes(command),
    );
    expect(missing).toEqual([]);
  });

  it("names the two commands of the recognition of speech (ADR 085)", () => {
    expect(BACKEND_COMMANDS.START_SPEECH_RECOGNITION).toBe("start_speech_recognition");
    expect(BACKEND_COMMANDS.CANCEL_SPEECH_RECOGNITION).toBe(
      "cancel_speech_recognition",
    );
    const registered = readRustRegisteredCommands();
    expect(registered).toContain("start_speech_recognition");
    expect(registered).toContain("cancel_speech_recognition");
  });

  it("names the commands of the subtitle files (ADR 085, ADR 094)", () => {
    expect(BACKEND_COMMANDS.SAVE_SUBTITLES).toBe("save_subtitles");
    expect(BACKEND_COMMANDS.OPEN_SUBTITLE_FILE).toBe("open_subtitle_file");
    const registered = readRustRegisteredCommands();
    expect(registered).toContain("save_subtitles");
    expect(registered).toContain("open_subtitle_file");
  });

  it("names the command that reads the starts of the pieces (ADR 091)", () => {
    expect(BACKEND_COMMANDS.EXPORT_PIECE_STARTS).toBe("export_piece_starts");
    expect(readRustRegisteredCommands()).toContain("export_piece_starts");
  });

  it("names the commands of the output size (ADR 104)", () => {
    expect(BACKEND_COMMANDS.READ_OUTPUT_SIZE).toBe("read_output_size");
    expect(BACKEND_COMMANDS.STOP_OUTPUT_SIZE).toBe("stop_output_size");
    const registered = readRustRegisteredCommands();
    expect(registered).toContain("read_output_size");
    expect(registered).toContain("stop_output_size");
  });

  it("names the eight commands of the subtitle window (ADR 091)", () => {
    expect([
      BACKEND_COMMANDS.OPEN_SUBTITLES_WINDOW,
      BACKEND_COMMANDS.UPDATE_SUBTITLES_WINDOW,
      BACKEND_COMMANDS.SET_CURRENT_SUBTITLE,
      BACKEND_COMMANDS.READ_SUBTITLE_LIST,
      BACKEND_COMMANDS.READ_CURRENT_SUBTITLE,
      BACKEND_COMMANDS.JUMP_TO_SUBTITLE,
      BACKEND_COMMANDS.RUN_SUBTITLES_SHORTCUT,
      BACKEND_COMMANDS.CLOSE_SUBTITLES_WINDOW,
    ]).toEqual([
      "open_subtitles_window",
      "update_subtitles_window",
      "set_current_subtitle",
      "read_subtitle_list",
      "read_current_subtitle",
      "jump_to_subtitle",
      "run_subtitles_shortcut",
      "close_subtitles_window",
    ]);
  });

  it("names the three commands of the requests of the subtitle window (ADR 094)", () => {
    const commands = [
      BACKEND_COMMANDS.ASK_MAIN_WINDOW,
      BACKEND_COMMANDS.TAKE_SUBTITLES_REQUEST,
      BACKEND_COMMANDS.ANSWER_SUBTITLES_REQUEST,
    ];
    expect(commands).toEqual([
      "ask_main_window",
      "take_subtitles_request",
      "answer_subtitles_request",
    ]);
    expect(readRustRegisteredCommands()).toEqual(expect.arrayContaining(commands));
  });

  it("names the seven commands of the AI window and of its server", () => {
    const commands = [
      BACKEND_COMMANDS.OPEN_AI_WINDOW,
      BACKEND_COMMANDS.FIT_AI_WINDOW,
      BACKEND_COMMANDS.CLOSE_AI_WINDOW,
      BACKEND_COMMANDS.READ_MCP_STATUS,
      BACKEND_COMMANDS.SET_MCP_ENABLED,
      BACKEND_COMMANDS.ROTATE_MCP_TOKEN,
      BACKEND_COMMANDS.READ_MCP_TOKEN,
    ];
    expect(commands).toEqual([
      "open_ai_window",
      "fit_ai_window",
      "close_ai_window",
      "read_mcp_status",
      "set_mcp_enabled",
      "rotate_mcp_token",
      "read_mcp_token",
    ]);
    const registered = readRustRegisteredCommands();
    expect(registered).toEqual(expect.arrayContaining(commands));
    // The AI client gives each path, so no page chooses a folder for it (ADR 122).
    expect(registered).not.toContain("choose_mcp_folder");
    expect(Object.values(BACKEND_COMMANDS)).not.toContain("choose_mcp_folder");
  });

  it("names the four commands of the pairing of AI clients (ADR 117)", () => {
    const commands = [
      BACKEND_COMMANDS.READ_MCP_PAIRING,
      BACKEND_COMMANDS.REFRESH_MCP_CODE,
      BACKEND_COMMANDS.REVOKE_MCP_CONNECTION,
      BACKEND_COMMANDS.MCP_BRIDGE_COMMAND,
    ];
    expect(commands).toEqual([
      "read_mcp_pairing",
      "refresh_mcp_code",
      "revoke_mcp_connection",
      "mcp_bridge_command",
    ]);
    expect(readRustRegisteredCommands()).toEqual(expect.arrayContaining(commands));
  });

  it("names the two commands of a read of the MCP server (ADR 116)", () => {
    const commands = [BACKEND_COMMANDS.TAKE_MCP_READ, BACKEND_COMMANDS.ANSWER_MCP_READ];
    expect(commands).toEqual(["take_mcp_read", "answer_mcp_read"]);
    expect(readRustRegisteredCommands()).toEqual(expect.arrayContaining(commands));
  });

  it("names the four commands of the speech model (ADR 085)", () => {
    expect(BACKEND_COMMANDS.SPEECH_MODEL_OFFER).toBe("speech_model_offer");
    expect(BACKEND_COMMANDS.START_SPEECH_MODEL_INSTALL).toBe(
      "start_speech_model_install",
    );
    expect(BACKEND_COMMANDS.CANCEL_SPEECH_MODEL_INSTALL).toBe(
      "cancel_speech_model_install",
    );
    expect(BACKEND_COMMANDS.REMOVE_SPEECH_MODEL).toBe("remove_speech_model");
    const registered = readRustRegisteredCommands();
    for (const command of [
      "speech_model_offer",
      "start_speech_model_install",
      "cancel_speech_model_install",
      "remove_speech_model",
    ]) {
      expect(registered).toContain(command);
    }
  });
});

describe("Backend event parity", () => {
  it("names the quit request event exactly as the Rust constant does", () => {
    // A rename on one side only leaves every quit held back by Rust with no dialog to answer
    // it (ADR 027), so the two copies of the name are compared here.
    const source = readFileSync(
      fileURLToPath(new URL("../../src-tauri/src/commands/quit.rs", import.meta.url)),
      "utf8",
    );
    const match = /pub const QUIT_REQUESTED_EVENT: &str = "([^"]+)";/.exec(source);

    expect(match).not.toBeNull();
    expect(match![1]).toBe(BACKEND_EVENTS.QUIT_REQUESTED);
  });

  it("names the menu action event exactly as the Rust constant does", () => {
    // A rename on one side only leaves every command item of the macOS menu with no listener,
    // so Open Media and Export in the menu would do nothing.
    expect(readRustEventConstant("menu.rs", "MENU_ACTION_EVENT")).toBe(
      BACKEND_EVENTS.MENU_ACTION,
    );
  });

  it("names the settings change event exactly as the Rust constant does", () => {
    // A rename on one side only leaves the other window on the document it loaded, and its
    // next save is refused as a conflict that the user did not cause.
    expect(
      readRustEventConstant("commands/settings.rs", "SETTINGS_CHANGED_EVENT"),
    ).toBe(BACKEND_EVENTS.SETTINGS_CHANGED);
  });

  it("names the Settings window navigate event exactly as the Rust constant does", () => {
    // A rename on one side only leaves an open Settings window on its tab when a control
    // opens it on another tab or on a preset.
    expect(readRustEventConstant("commands/settings_window.rs", "NAVIGATE_EVENT")).toBe(
      BACKEND_EVENTS.SETTINGS_WINDOW_NAVIGATE,
    );
  });

  it("names the Settings window draft event exactly as the Rust constant does", () => {
    // Rust sends this event for each report of the Settings window and when it destroys that
    // window. A rename on one side only leaves the quit guard naming no draft, or a draft of a
    // window that is gone.
    expect(readRustEventConstant("commands/settings_window.rs", "DRAFT_EVENT")).toBe(
      BACKEND_EVENTS.SETTINGS_WINDOW_DRAFT,
    );
  });

  it("names the preference change event exactly as the Rust constant does", () => {
    // A rename on one side only leaves the main window on the theme, the language and the
    // timecode format that it loaded with.
    expect(
      readRustEventConstant("commands/preferences.rs", "PREFERENCES_CHANGED_EVENT"),
    ).toBe(BACKEND_EVENTS.PREFERENCES_CHANGED);
  });

  it("names the forced probe event exactly as the Rust constant does", () => {
    // A rename on one side only leaves the main window on the capabilities of the old ffmpeg
    // after the Settings window changed the path.
    expect(
      readRustEventConstant(
        "commands/capabilities.rs",
        "CAPABILITY_PROBE_FORCED_EVENT",
      ),
    ).toBe(BACKEND_EVENTS.CAPABILITY_PROBE_FORCED);
  });

  it("names the event of the speech engines exactly as the Rust constant does", () => {
    // A rename on one side only leaves each window on the state of the engines from before an
    // install or a removal of the speech model, so the Speech tab would still offer the
    // download of a model that is there.
    expect(
      readRustEventConstant("commands/speech_model.rs", "ENGINES_CHANGED_EVENT"),
    ).toBe(BACKEND_EVENTS.SPEECH_ENGINES_CHANGED);
  });

  it("names the events of the subtitle window exactly as the Rust constants do", () => {
    // A rename on one side only leaves the subtitle window on its first list or its first mark, or
    // its jumps, its keys and its requests with no effect.
    const file = "commands/subtitles_window.rs";
    expect(readRustEventConstant(file, "LIST_CHANGED_EVENT")).toBe(
      BACKEND_EVENTS.SUBTITLES_WINDOW_LIST_CHANGED,
    );
    expect(readRustEventConstant(file, "CURRENT_CHANGED_EVENT")).toBe(
      BACKEND_EVENTS.SUBTITLES_WINDOW_CURRENT_CHANGED,
    );
    expect(readRustEventConstant(file, "JUMP_EVENT")).toBe(
      BACKEND_EVENTS.SUBTITLES_WINDOW_JUMP,
    );
    expect(readRustEventConstant(file, "SHORTCUT_EVENT")).toBe(
      BACKEND_EVENTS.SUBTITLES_WINDOW_SHORTCUT,
    );
    expect(readRustEventConstant(file, "REQUEST_EVENT")).toBe(
      BACKEND_EVENTS.SUBTITLES_WINDOW_REQUEST,
    );
  });

  it("names the event of the MCP server exactly as the Rust constant does", () => {
    // A rename on one side only leaves the AI button without its dot after the server started, and
    // the AI window on a server that stopped.
    expect(readRustEventConstant("commands/mcp.rs", "MCP_CHANGED_EVENT")).toBe(
      BACKEND_EVENTS.MCP_CHANGED,
    );
  });

  it("names the event of a read of the MCP server exactly as the Rust constant does", () => {
    // A rename on one side only leaves each read with no answer, so the server could not start.
    expect(readRustEventConstant("mcp/project.rs", "READ_EVENT")).toBe(
      BACKEND_EVENTS.MCP_READ,
    );
  });

  it("names the preset-tested event exactly as the Rust constant does", () => {
    // A rename on one side only leaves the other window on the stored results from before
    // the test.
    expect(
      readRustEventConstant("commands/preset_test.rs", "PRESET_TESTED_EVENT"),
    ).toBe(BACKEND_EVENTS.PRESET_TESTED);
  });
});

/** Reads the value of `pub const <name>: &str = "...";` from a file under `src-tauri/src`. */
function readRustEventConstant(file: string, name: string): string | null {
  const source = readFileSync(
    fileURLToPath(new URL(`../../src-tauri/src/${file}`, import.meta.url)),
    "utf8",
  );
  const match = new RegExp(`pub const ${name}: &str = "([^"]+)";`).exec(source);
  return match === null ? null : match[1];
}

describe("startEventListener", () => {
  /** A subscription whose promise the test settles, so a test can order it after a release. */
  function createSubscription() {
    let resolve: (unlisten: UnlistenFn) => void = () => undefined;
    let reject: (error: unknown) => void = () => undefined;
    const promise = new Promise<UnlistenFn>((resolvePromise, rejectPromise) => {
      resolve = resolvePromise;
      reject = rejectPromise;
    });
    let handler: ((payload: unknown) => void) | null = null;
    const subscribe: EventSubscribe = (next) => {
      handler = next;
      return promise;
    };
    return {
      subscribe,
      resolve,
      reject,
      send: (payload: unknown) => {
        handler?.(payload);
      },
    };
  }

  async function flushPromises(): Promise<void> {
    await Promise.resolve();
    await Promise.resolve();
  }

  it("passes each payload to the handler until the release, and releases once", async () => {
    const subscription = createSubscription();
    const unlisten = vi.fn();
    const onPayload = vi.fn();
    const release = startEventListener(subscription.subscribe, onPayload);
    subscription.resolve(unlisten);
    await flushPromises();

    subscription.send("a");
    release();
    release();
    subscription.send("b");
    expect(onPayload.mock.calls).toEqual([["a"]]);
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("releases a subscription that resolves after the release", async () => {
    // React StrictMode releases the effect once before the subscription resolves.
    const subscription = createSubscription();
    const unlisten = vi.fn();
    const onPayload = vi.fn();
    const release = startEventListener(subscription.subscribe, onPayload);

    release();
    subscription.resolve(unlisten);
    await flushPromises();
    subscription.send("late");
    expect(unlisten).toHaveBeenCalledTimes(1);
    expect(onPayload).not.toHaveBeenCalled();
  });

  it("survives a refused subscription and a subscribe that throws", async () => {
    const subscription = createSubscription();
    const release = startEventListener(subscription.subscribe, vi.fn());
    subscription.reject(new Error("listen refused"));
    await flushPromises();
    expect(() => release()).not.toThrow();

    const releaseThrown = startEventListener(() => {
      throw new Error("no runtime");
    }, vi.fn());
    expect(() => releaseThrown()).not.toThrow();
  });

  it("calls onReady once the subscription is in place, and not after the release", async () => {
    const subscription = createSubscription();
    const onReady = vi.fn();
    const release = startEventListener(subscription.subscribe, vi.fn(), onReady);
    expect(onReady).not.toHaveBeenCalled();
    subscription.resolve(vi.fn());
    await flushPromises();
    expect(onReady).toHaveBeenCalledTimes(1);
    release();

    const late = createSubscription();
    const lateReady = vi.fn();
    const releaseLate = startEventListener(late.subscribe, vi.fn(), lateReady);
    releaseLate();
    late.resolve(vi.fn());
    await flushPromises();
    expect(lateReady).not.toHaveBeenCalled();
  });

  it("calls onReady when the subscription is refused or throws, so a caller still reads", async () => {
    const refused = createSubscription();
    const onRefused = vi.fn();
    startEventListener(refused.subscribe, vi.fn(), onRefused);
    refused.reject(new Error("listen refused"));
    await flushPromises();
    expect(onRefused).toHaveBeenCalledTimes(1);

    const onThrown = vi.fn();
    startEventListener(
      () => {
        throw new Error("no runtime");
      },
      vi.fn(),
      onThrown,
    );
    expect(onThrown).not.toHaveBeenCalled();
    await flushPromises();
    expect(onThrown).toHaveBeenCalledTimes(1);
  });
});

describe("listenWindowEvent", () => {
  it("listens in the current window, so an event sent to another window is not heard", async () => {
    const handler = vi.fn();
    await listenWindowEvent(BACKEND_EVENTS.QUIT_REQUESTED, handler);
    expect(webviewWindow.listen).toHaveBeenCalledWith(
      "app:quit-requested",
      expect.any(Function),
    );
    const deliver = webviewWindow.listen.mock.calls[0]?.[1];
    deliver?.({ payload: null });
    expect(handler).toHaveBeenCalledWith(null);
  });

  it("passes the unwrapped payload through a custom listen", async () => {
    let deliver: ((event: { payload: unknown }) => void) | null = null;
    const listen: ListenFn = (_event, handler) => {
      deliver = handler as (event: { payload: unknown }) => void;
      return Promise.resolve(() => {});
    };
    const handler = vi.fn();
    await listenWindowEvent(BACKEND_EVENTS.SETTINGS_WINDOW_DRAFT, handler, listen);
    deliver!({ payload: { name: null, origin: "settings" } });
    expect(handler).toHaveBeenCalledWith({ name: null, origin: "settings" });
  });

  it("names the listen of the current window", async () => {
    webviewWindow.listen.mockClear();
    await listenInCurrentWindow("settings-window:navigate", () => {});
    expect(webviewWindow.listen).toHaveBeenCalledTimes(1);
  });
});

describe("Backend event names", () => {
  it("are distinct", () => {
    // Two events with one name would reach a listener that validates another payload.
    const names = Object.values(BACKEND_EVENTS);
    expect(new Set(names).size).toBe(names.length);
  });
});
