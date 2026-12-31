/**
 * Tauri IPC abstraction and backend command constants.
 *
 * Centralizes backend command identifiers in one place to guarantee contract parity
 * and enables dependency injection of invoke implementations for testing.
 */

import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

/**
 * Stable backend Tauri command names implemented in Rust.
 */
export const BACKEND_COMMANDS = {
  IMPORT_MEDIA: "import_media",
  READ_SOURCE_REVISION: "read_source_revision",
  LOAD_PROJECT: "load_project",
  SAVE_PROJECT: "save_project",
  START_RECOVERY: "start_recovery",
  LIST_AUTOSAVES: "list_autosaves",
  WRITE_AUTOSAVE: "write_autosave",
  REMOVE_AUTOSAVE: "remove_autosave",
  READ_AUTOSAVE: "read_autosave",
  MATCH_SOURCE_AUTOSAVES: "match_source_autosaves",
  FIND_PROJECT_AUTOSAVE: "find_project_autosave",
  START_CAPABILITY_PROBE: "start_capability_probe",
  TEST_PRESET: "test_preset",
  PRESET_TEST_RESULTS: "preset_test_results",
  LOAD_SETTINGS: "load_settings",
  SAVE_SETTINGS: "save_settings",
  RESTORE_DEFAULT_PRESETS: "restore_default_presets",
  RESET_SETTINGS: "reset_settings",
  START_EXPORT: "start_export",
  CANCEL_EXPORT: "cancel_export",
  EXPORT_FRAME: "export_frame",
  EXPORT_QUEUE_SNAPSHOT: "export_queue_snapshot",
  REVEAL_EXPORT_OUTPUT: "reveal_export_output",
  CONFIRM_QUIT: "confirm_quit",
  SET_WINDOW_BORDER_THEME: "set_window_border_theme",
  OPEN_SETTINGS_WINDOW: "open_settings_window",
  TAKE_SETTINGS_WINDOW_REQUEST: "take_settings_window_request",
  CLOSE_SETTINGS_WINDOW: "close_settings_window",
  REPORT_SETTINGS_DRAFT: "report_settings_draft",
  BROADCAST_PREFERENCE: "broadcast_preference",
  OPEN_PREVIEW_WINDOW: "open_preview_window",
  ACK_PREVIEW_WINDOW: "ack_preview_window",
  CLOSE_PREVIEW_WINDOW: "close_preview_window",
  RECORD_CUE_TRACE: "record_cue_trace",
  START_WAVEFORM: "start_waveform",
  CANCEL_WAVEFORM: "cancel_waveform",
  WAVEFORM_CACHE_USAGE: "waveform_cache_usage",
  CLEAR_WAVEFORM_CACHE: "clear_waveform_cache",
  START_LOUDNESS_MEASUREMENT: "start_loudness_measurement",
  CANCEL_LOUDNESS_MEASUREMENT: "cancel_loudness_measurement",
  FFMPEG_DOWNLOAD_OFFER: "ffmpeg_download_offer",
  START_FFMPEG_INSTALL: "start_ffmpeg_install",
  CANCEL_FFMPEG_INSTALL: "cancel_ffmpeg_install",
  BUILD_INFO: "build_info",
  /** The state of each speech engine (ADR 085, `src/features/speech/client.ts`). */
  SPEECH_ENGINE_STATUS: "speech_engine_status",
  /**
   * The offer, the install and the removal of the speech model, on the Speech tab of the
   * Settings window (ADR 085, `src/features/speech/model/client.ts`).
   */
  SPEECH_MODEL_OFFER: "speech_model_offer",
  START_SPEECH_MODEL_INSTALL: "start_speech_model_install",
  CANCEL_SPEECH_MODEL_INSTALL: "cancel_speech_model_install",
  REMOVE_SPEECH_MODEL: "remove_speech_model",
  /**
   * The recognition of the speech of the export (ADR 085,
   * `src/features/speech/recognition/client.ts`).
   */
  START_SPEECH_RECOGNITION: "start_speech_recognition",
  CANCEL_SPEECH_RECOGNITION: "cancel_speech_recognition",
  /**
   * The subtitle files (`src/features/speech/subtitles/`): the save of cues as a SubRip file or as a
   * JSON file (ADR 085, ADR 094), and the read of such a file (ADR 094). The main window and the
   * subtitle window can call the first one, and only the subtitle window the second one.
   */
  SAVE_SUBTITLES: "save_subtitles",
  OPEN_SUBTITLE_FILE: "open_subtitle_file",
  /**
   * The start of each piece of an export in its audio (ADR 091,
   * `src/features/speech/pieceStarts/client.ts`).
   */
  EXPORT_PIECE_STARTS: "export_piece_starts",
  /** The picture size of an export (ADR 104, `src/features/export/outputSize.ts`). */
  READ_OUTPUT_SIZE: "read_output_size",
  STOP_OUTPUT_SIZE: "stop_output_size",
  /**
   * The subtitle window (ADR 091, `src/features/speech/subtitlesWindow/client.ts`). The main window
   * calls the first three, and the page of the subtitle window the other five.
   */
  OPEN_SUBTITLES_WINDOW: "open_subtitles_window",
  UPDATE_SUBTITLES_WINDOW: "update_subtitles_window",
  SET_CURRENT_SUBTITLE: "set_current_subtitle",
  READ_SUBTITLE_LIST: "read_subtitle_list",
  READ_CURRENT_SUBTITLE: "read_current_subtitle",
  JUMP_TO_SUBTITLE: "jump_to_subtitle",
  RUN_SUBTITLES_SHORTCUT: "run_subtitles_shortcut",
  CLOSE_SUBTITLES_WINDOW: "close_subtitles_window",
  /**
   * The requests of the subtitle window to the main window (ADR 094,
   * `src/features/speech/subtitlesWindow/requestClient.ts`). The page of the subtitle window calls
   * the first one, and the main window the other two.
   */
  ASK_MAIN_WINDOW: "ask_main_window",
  TAKE_SUBTITLES_REQUEST: "take_subtitles_request",
  ANSWER_SUBTITLES_REQUEST: "answer_subtitles_request",
  /**
   * The AI window and the local MCP server (`src/features/mcp/client.ts`). The main window calls the
   * first one, and both windows call `read_mcp_status`. Only the page of the AI window calls the
   * others. `read_mcp_token` is the only one whose answer holds the token.
   */
  OPEN_AI_WINDOW: "open_ai_window",
  FIT_AI_WINDOW: "fit_ai_window",
  CLOSE_AI_WINDOW: "close_ai_window",
  READ_MCP_STATUS: "read_mcp_status",
  SET_MCP_ENABLED: "set_mcp_enabled",
  /** The folder dialog of the AI window (ADR 121, `src/features/mcp/folderDialog.ts`). */
  CHOOSE_MCP_FOLDER: "choose_mcp_folder",
  ROTATE_MCP_TOKEN: "rotate_mcp_token",
  READ_MCP_TOKEN: "read_mcp_token",
  /**
   * The pairing of AI clients with the server (ADR 117, `src/features/mcp/client.ts`). Only the page of
   * the AI window calls them. The answers of the first two can hold a connection code.
   */
  READ_MCP_PAIRING: "read_mcp_pairing",
  REFRESH_MCP_CODE: "refresh_mcp_code",
  REVOKE_MCP_CONNECTION: "revoke_mcp_connection",
  MCP_BRIDGE_COMMAND: "mcp_bridge_command",
  /**
   * The request of one `mcp:read` and the answer to it (ADR 116,
   * `src/features/mcpProject/bridge.ts`). Only the page of the main window calls them.
   */
  TAKE_MCP_READ: "take_mcp_read",
  ANSWER_MCP_READ: "answer_mcp_read",
} as const;

export type BackendCommand = (typeof BACKEND_COMMANDS)[keyof typeof BACKEND_COMMANDS];

/**
 * Stable backend Tauri event names emitted from Rust.
 *
 * A Tauri listener of the frontend hears an event that Rust sends to every window, so a
 * payload that one window caused names that window in `origin`, and a receiver ignores its
 * own. No page emits an event itself: the Settings window, the subtitle window and the AI window
 * hold no emit permission, because an emit could send any event to any window, such as the quit
 * request of ADR 027. A page that must reach another window calls a command, and Rust sends the event.
 */
export const BACKEND_EVENTS = {
  CAPABILITY_PROBE: "ffmpeg:capability-probe",
  /**
   * A forced capability probe, announced to every window with the label of the window that
   * forced it (`src/features/ffmpeg/events.ts`).
   */
  CAPABILITY_PROBE_FORCED: "ffmpeg:capability-probe-forced",
  /**
   * A preset test stored its result, with the label of the window that ran it
   * (`src/features/settings/presetTestStore.ts`). The other window reads the stored results
   * again.
   */
  PRESET_TESTED: "ffmpeg:preset-tested",
  /**
   * The settings document that a write stored, with the label of the window that asked for
   * the write (`src/features/settings/settingsSync.ts`).
   */
  SETTINGS_CHANGED: "settings:changed",
  EXPORT_PROGRESS: "export:progress",
  /** An application exit that Rust held back until the frontend decides (ADR 027). */
  QUIT_REQUESTED: "app:quit-requested",
  /**
   * A command item of the macOS application menu. The payload is the name of its action, such
   * as `"openMedia"` (`src/components/layout/nativeMenuActions.ts`).
   */
  MENU_ACTION: "app:menu-action",
  /**
   * Tells the Settings window to take the request that an opening stored. The payload is
   * empty (`src/features/settings/settingsWindowClient.ts`).
   */
  SETTINGS_WINDOW_NAVIGATE: "settings-window:navigate",
  /**
   * A preference that lives in web view storage changed in one window
   * (`src/features/settings/preferenceSync.ts`). Rust sends it for `broadcast_preference`.
   */
  PREFERENCES_CHANGED: "preferences:changed",
  /**
   * The name of the unsaved preset draft of the Settings window, or null, for the quit guard
   * of the main window (`src/features/settings/settingsWindowDraft.ts`). Rust sends it for
   * `report_settings_draft`, and with null when the Settings window is destroyed.
   */
  SETTINGS_WINDOW_DRAFT: "settings-window:draft",
  /**
   * An install of the speech model ended with success, or a removal of the model ended. The
   * payload is null. Each window reads `speech_engine_status` again
   * (`src/features/speech/store.ts`, ADR 085).
   */
  SPEECH_ENGINES_CHANGED: "speech:engines-changed",
  /**
   * The messages of the subtitle window (ADR 091,
   * `src/features/speech/subtitlesWindow/listeners.ts`). Rust sends the first two to an open
   * subtitle window when a new list or a new current row is stored, and their payload is empty. A
   * new window gets no event of a list, because its page reads the list when it opens. Rust sends
   * the other three to the main window: two for `jump_to_subtitle` and `run_subtitles_shortcut`,
   * and one with the number of a request for `ask_main_window` (ADR 094).
   */
  SUBTITLES_WINDOW_LIST_CHANGED: "subtitles-window:list-changed",
  SUBTITLES_WINDOW_CURRENT_CHANGED: "subtitles-window:current-changed",
  SUBTITLES_WINDOW_JUMP: "subtitles-window:jump",
  SUBTITLES_WINDOW_SHORTCUT: "subtitles-window:shortcut",
  SUBTITLES_WINDOW_REQUEST: "subtitles-window:request",
  /**
   * The local MCP server started, stopped or failed, or its token changed. The payload is empty. The
   * main window and the AI window read `read_mcp_status` again (`src/features/mcp/statusMonitor.ts`).
   * A change of `busy` sends no event.
   */
  MCP_CHANGED: "mcp:changed",
  /**
   * A read of the project for the local MCP server waits (ADR 116). The payload is the ID of the read
   * alone, because a listener of any window can hear it. The main window takes the request with
   * `take_mcp_read` and answers with `answer_mcp_read` (`src/features/mcpProject/bridge.ts`).
   */
  MCP_READ: "mcp:read",
} as const;

export type BackendEvent = (typeof BACKEND_EVENTS)[keyof typeof BACKEND_EVENTS];

/**
 * Signature for Tauri invoke-compatible functions.
 */
export type InvokeFn = <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;

/**
 * Type-safe invoke wrapper around `@tauri-apps/api/core` invoke.
 *
 * @param cmd The typed backend command identifier to execute.
 * @param args Optional arguments passed to the command.
 * @param invokeFn Optional custom invoke implementation (defaults to Tauri core invoke).
 * @returns The resolved result from the backend command.
 */
export async function invokeCommand<T>(
  cmd: BackendCommand,
  args?: Record<string, unknown>,
  invokeFn: InvokeFn = tauriInvoke,
): Promise<T> {
  return await invokeFn<T>(cmd, args);
}

/**
 * Function type returned by Tauri event listeners to unsubscribe.
 */
export type UnlistenFn = () => void;

/**
 * Signature for Tauri listen-compatible functions.
 */
export type ListenFn = <T>(
  event: string,
  handler: (event: { payload: T }) => void,
) => Promise<UnlistenFn>;

/**
 * Type-safe event listener wrapper around `@tauri-apps/api/event` listen.
 *
 * @param event The typed backend event identifier to subscribe to.
 * @param handler Callback receiving the unwrapped payload when the event fires.
 * @param listenFn Optional custom listen implementation (defaults to Tauri event listen).
 * @returns Promise resolving to an unlisten function.
 */
export async function listenEvent<T>(
  event: BackendEvent,
  handler: (payload: T) => void,
  listenFn: ListenFn = tauriListen,
): Promise<UnlistenFn> {
  return await listenFn<T>(event, (eventObj) => handler(eventObj.payload));
}

/**
 * The listen function of the current window: it hears an event that Rust sent to this window
 * (`emit_to`) or to every window (`emit`), and not an event that was sent to another window.
 * `listen` hears every event of every window.
 *
 * It throws outside the Tauri shell, where the window has no metadata, as `listen` fails
 * there.
 */
export const listenInCurrentWindow: ListenFn = (event, handler) =>
  getCurrentWebviewWindow().listen(event, handler);

/**
 * Type-safe event listener for an event that is sent to one window. Use it for an event that
 * only this window may act on, such as the quit request of ADR 027, so that the other window
 * never acts on it as well.
 *
 * @param event The typed backend event identifier to subscribe to.
 * @param handler Callback receiving the unwrapped payload when the event fires.
 * @param listenFn Optional custom listen implementation (defaults to the current window).
 */
export async function listenWindowEvent<T>(
  event: BackendEvent,
  handler: (payload: T) => void,
  listenFn: ListenFn = listenInCurrentWindow,
): Promise<UnlistenFn> {
  return await listenEvent<T>(event, handler, listenFn);
}

/** Subscribes a handler to one event and resolves to its release. A test passes a fake. */
export type EventSubscribe = (
  handler: (payload: unknown) => void,
) => Promise<UnlistenFn>;

/**
 * Subscribes `onPayload` with `subscribe`, and returns the function that releases the
 * subscription, for an effect of a React component.
 *
 * The subscription resolves after this returns. React StrictMode runs the release once before
 * that in development, so a subscription that resolves late is released at once, and an event
 * that arrives after the release runs nothing. A refused subscription, and a `subscribe` that
 * throws because no Tauri runtime answers, leave nothing to release.
 *
 * `onReady` runs once, when the subscription is in place or could not be put in place, and
 * not after the release. A caller reads there the state that an event before that moment
 * would have announced, so no announcement falls between the read and the subscription.
 */
export function startEventListener(
  subscribe: EventSubscribe,
  onPayload: (payload: unknown) => void,
  onReady?: () => void,
): () => void {
  let released = false;
  let unlisten: UnlistenFn | null = null;
  const ready = () => {
    if (!released) {
      onReady?.();
    }
  };
  let subscription: Promise<UnlistenFn>;
  try {
    subscription = subscribe((payload) => {
      if (!released) {
        onPayload(payload);
      }
    });
  } catch {
    // The read still runs, after this returns, as it does for a subscription that resolves.
    void Promise.resolve().then(ready);
    return () => {
      released = true;
    };
  }
  subscription.then(
    (unlistenFn) => {
      if (released) {
        unlistenFn();
      } else {
        unlisten = unlistenFn;
        ready();
      }
    },
    () => {
      // Nothing is subscribed, so nothing is released.
      ready();
    },
  );
  return () => {
    released = true;
    const unlistenFn = unlisten;
    unlisten = null;
    unlistenFn?.();
  };
}
