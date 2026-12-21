/**
 * Carries the preferences that live in web view storage from one window to the other.
 *
 * The theme, the interface language, the timecode format, the number of autosaves to keep
 * (ADR 089) and the engine of speech recognition (ADR 085) are not part of the settings file.
 * Each window reads them from web view storage once, when it loads, and the Settings window
 * changes them. Storage is shared, but no window hears a write of
 * another, so the setter of each preference also calls `broadcast_preference` with the new
 * value. Rust checks the key and the value and sends `preferences:changed` to every window,
 * with the label of the calling window. The page holds no emit permission, because an emit
 * could send any event to the main window (`src-tauri/src/commands/preferences.rs`). The
 * other window applies the value that the event carries. It does not read storage again,
 * because a read there can still return the old value, and it does not broadcast again, so one
 * change makes one event.
 *
 * A window that loads reads storage before its subscription is in place. A change that the other
 * window stores and sends in that time reaches no listener. For the engine of speech recognition,
 * the main window therefore reads storage again once the subscription is in place, unless an
 * event of the engine came first: that event is the newer value. That read applies only a valid
 * stored value, so storage that cannot be read keeps the value of the window. As above, the read
 * can still return the old value when the write of the other window has not reached the storage
 * of this window yet. The change is then lost until the main window loads again. The Settings
 * window does not read again: it is the window that changes the engine, and a read there could
 * undo a change whose write to storage failed. The theme, the language, the timecode format and
 * the number of autosaves do not read again yet.
 *
 * The preview mute and the timeline height belong to the main window alone and are not sent.
 *
 * Mount `usePreferenceSync` once in each window.
 */

import { useEffect } from "react";
import { speechEnginePreferenceStore } from "@/features/speech/enginePreference";
import type { SpeechEngineChoice } from "@/features/speech/types";
import { isSpeechEngineChoice } from "@/features/speech/validation";
import {
  LANGUAGE_PREFERENCES,
  setLanguagePreference,
  type LanguagePreference,
} from "@/i18n";
import {
  BACKEND_COMMANDS,
  BACKEND_EVENTS,
  invokeCommand,
  listenEvent,
  startEventListener,
  type EventSubscribe,
  type InvokeFn,
} from "@/lib/ipc";
import { isThemePreference, type ThemePreference } from "@/lib/theme";
import type { TimecodeFormat } from "@/lib/timecode";
import {
  getCurrentWindowLabel,
  isForeignOrigin,
  MAIN_WINDOW_LABEL,
} from "@/lib/windowLabel";
import {
  autosaveCountPreferenceStore,
  isAutosaveCount,
  type AutosaveCount,
} from "./autosaveCountPreference";
import { themePreferenceStore } from "./themePreference";
import { isTimecodeFormat, timecodePreferenceStore } from "./timecodePreference";

/** One preference and its new value. */
export type PreferenceChange =
  | { readonly key: "theme"; readonly value: ThemePreference }
  | { readonly key: "language"; readonly value: LanguagePreference }
  | { readonly key: "timecodeFormat"; readonly value: TimecodeFormat }
  | { readonly key: "autosaveCount"; readonly value: AutosaveCount }
  | { readonly key: "speechEngine"; readonly value: SpeechEngineChoice };

/** The payload of `preferences:changed`. */
export type PreferenceChangedPayload = PreferenceChange & {
  /** The label of the window that changed the preference. */
  readonly origin: string;
};

function isLanguagePreferenceValue(value: unknown): value is LanguagePreference {
  return (
    typeof value === "string" &&
    (LANGUAGE_PREFERENCES as readonly string[]).includes(value)
  );
}

/**
 * Reads a `preferences:changed` payload, or returns null when it names no known preference, a
 * value that preference does not take, or no window.
 */
export function validatePreferenceChangedPayload(
  value: unknown,
): PreferenceChangedPayload | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const candidate = value as Record<string, unknown>;
  const origin = candidate.origin;
  if (typeof origin !== "string" || origin.length === 0) {
    return null;
  }
  const raw = candidate.value;
  switch (candidate.key) {
    case "theme":
      return isThemePreference(raw) ? { key: "theme", value: raw, origin } : null;
    case "language":
      return isLanguagePreferenceValue(raw)
        ? { key: "language", value: raw, origin }
        : null;
    case "timecodeFormat":
      return isTimecodeFormat(raw)
        ? { key: "timecodeFormat", value: raw, origin }
        : null;
    case "autosaveCount":
      return isAutosaveCount(raw) ? { key: "autosaveCount", value: raw, origin } : null;
    case "speechEngine":
      return isSpeechEngineChoice(raw)
        ? { key: "speechEngine", value: raw, origin }
        : null;
    default:
      return null;
  }
}

/** What a broadcast uses. A test passes a fake invoke. */
export interface PreferenceBroadcastOptions {
  /** Calls `broadcast_preference`. Defaults to the Tauri invoke. */
  readonly invoke?: InvokeFn;
}

/**
 * Sends a change to the other windows through Rust (`broadcast_preference`). Rust adds the
 * label of this window as the origin. A failed call, also outside the Tauri shell, leaves the
 * other window on its old value until it loads again, which is the state before this module
 * existed, so the failure is ignored. Only the Settings window holds the permission of the
 * command (ADR 038): a setter that a later change adds to the main window must also be granted
 * `allow-broadcast-preference` there, or its broadcast is refused without a message.
 */
export function broadcastPreferenceChange(
  change: PreferenceChange,
  options: PreferenceBroadcastOptions = {},
): void {
  const invoke = options.invoke ?? invokeCommand;
  try {
    void invoke<unknown>(BACKEND_COMMANDS.BROADCAST_PREFERENCE, {
      key: change.key,
      value: change.value,
    }).catch(() => {});
  } catch {
    // No Tauri runtime answered.
  }
}

/** Stores the theme, applies it in this window, and sends it to the other windows. */
export function changeThemePreference(
  preference: ThemePreference,
  options?: PreferenceBroadcastOptions,
): void {
  if (!isThemePreference(preference)) {
    return;
  }
  themePreferenceStore.getState().setPreference(preference);
  broadcastPreferenceChange({ key: "theme", value: preference }, options);
}

/** Stores the timecode format, applies it in this window, and sends it to the other windows. */
export function changeTimecodeFormat(
  format: TimecodeFormat,
  options?: PreferenceBroadcastOptions,
): void {
  if (!isTimecodeFormat(format)) {
    return;
  }
  timecodePreferenceStore.getState().setFormat(format);
  broadcastPreferenceChange({ key: "timecodeFormat", value: format }, options);
}

/**
 * Stores the number of autosaves to keep (ADR 089), applies it in this window, and sends it to
 * the other windows.
 */
export function changeAutosaveCount(
  count: AutosaveCount,
  options?: PreferenceBroadcastOptions,
): void {
  if (!isAutosaveCount(count)) {
    return;
  }
  autosaveCountPreferenceStore.getState().setCount(count);
  broadcastPreferenceChange({ key: "autosaveCount", value: count }, options);
}

/**
 * Stores the engine of speech recognition (ADR 085), applies it in this window, and sends it to
 * the other windows.
 */
export function changeSpeechEngine(
  engine: SpeechEngineChoice,
  options?: PreferenceBroadcastOptions,
): void {
  if (!isSpeechEngineChoice(engine)) {
    return;
  }
  speechEnginePreferenceStore.getState().setEngine(engine);
  broadcastPreferenceChange({ key: "speechEngine", value: engine }, options);
}

/**
 * Sends a language preference to the other windows. The language control stores and applies
 * it in this window first (`languageMenuController.ts`), and calls this only when that
 * succeeded.
 */
export function broadcastLanguagePreference(
  preference: LanguagePreference,
  options?: PreferenceBroadcastOptions,
): void {
  broadcastPreferenceChange({ key: "language", value: preference }, options);
}

/** How a window applies a change of another window. A test passes fakes. */
export interface PreferenceTargets {
  readonly applyTheme: (preference: ThemePreference) => void;
  readonly applyLanguage: (preference: LanguagePreference) => void;
  readonly applyTimecodeFormat: (format: TimecodeFormat) => void;
  readonly applyAutosaveCount: (count: AutosaveCount) => void;
  readonly applySpeechEngine: (engine: SpeechEngineChoice) => void;
  /** Reads the engine from storage again and applies it, with no write and no broadcast. */
  readonly reloadSpeechEngine: () => void;
}

/**
 * The targets of the application: the preference stores, and the default i18next instance.
 * None of them writes storage or emits.
 */
export const APPLICATION_PREFERENCE_TARGETS: PreferenceTargets = {
  applyTheme: (preference) => {
    themePreferenceStore.getState().adoptPreference(preference);
  },
  applyLanguage: (preference) => {
    // `storage: null` changes the language and writes nothing.
    setLanguagePreference(preference, { storage: null }).catch((error: unknown) => {
      console.error("Failed to apply the language of another window:", error);
    });
  },
  applyTimecodeFormat: (format) => {
    timecodePreferenceStore.getState().adoptFormat(format);
  },
  applyAutosaveCount: (count) => {
    autosaveCountPreferenceStore.getState().adoptCount(count);
  },
  applySpeechEngine: (engine) => {
    speechEnginePreferenceStore.getState().adoptEngine(engine);
  },
  reloadSpeechEngine: () => {
    speechEnginePreferenceStore.getState().reloadEngine();
  },
};

/** Applies one change through `targets`. */
export function applyPreferenceChange(
  change: PreferenceChange,
  targets: PreferenceTargets,
): void {
  switch (change.key) {
    case "theme":
      targets.applyTheme(change.value);
      return;
    case "language":
      targets.applyLanguage(change.value);
      return;
    case "timecodeFormat":
      targets.applyTimecodeFormat(change.value);
      return;
    case "autosaveCount":
      targets.applyAutosaveCount(change.value);
      return;
    case "speechEngine":
      targets.applySpeechEngine(change.value);
      return;
  }
}

/** What `startPreferenceSync` reads and calls. A test passes fakes. */
export interface PreferenceSyncOptions {
  /** Subscribes to `preferences:changed`. Defaults to the Tauri event. */
  readonly subscribe?: EventSubscribe;
  /** The label of this window. Defaults to the label of the current Tauri window. */
  readonly ownLabel?: string | null;
  /** Defaults to `APPLICATION_PREFERENCE_TARGETS`. */
  readonly targets?: PreferenceTargets;
}

/**
 * Applies each valid change of another window, and returns the function that stops it. A
 * payload that fails validation, and a payload of this window, do nothing. In the main window,
 * once the subscription is in place (or could not be put in place), it reads the engine of speech
 * recognition from storage again, unless an event of the engine came first (see the module
 * comment).
 */
export function startPreferenceSync(options: PreferenceSyncOptions = {}): () => void {
  const subscribe =
    options.subscribe ??
    ((handler) => listenEvent<unknown>(BACKEND_EVENTS.PREFERENCES_CHANGED, handler));
  const ownLabel =
    options.ownLabel !== undefined ? options.ownLabel : getCurrentWindowLabel();
  const targets = options.targets ?? APPLICATION_PREFERENCE_TARGETS;
  let speechEngineArrived = false;
  return startEventListener(
    subscribe,
    (raw) => {
      const payload = validatePreferenceChangedPayload(raw);
      if (payload !== null && isForeignOrigin(payload.origin, ownLabel)) {
        if (payload.key === "speechEngine") {
          speechEngineArrived = true;
        }
        applyPreferenceChange(payload, targets);
      }
    },
    () => {
      if (ownLabel === MAIN_WINDOW_LABEL && !speechEngineArrived) {
        targets.reloadSpeechEngine();
      }
    },
  );
}

/** Mounts `startPreferenceSync` for the life of the component. */
export function usePreferenceSync(): void {
  useEffect(() => startPreferenceSync(), []);
}
