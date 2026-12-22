/**
 * Domain and wire types for application settings and export presets in QuipClip.
 *
 * Implements wire contract for settings commands and on-disk settings schema (ADR 013).
 */

import type { ExportStreams } from "@/features/export/types";
import type { Rational, Resolution } from "@/types/project";

/**
 * The canonical schema version for settings.json.
 *
 * Version 2 adds `pixelFormat`, `videoOptions`, and `audioOptions` to each preset. Version 3
 * adds `audioGainTenthsDb` (ADR 054). Version 4 adds `adjustAudioGainByDefault` (ADR 080).
 * Version 5 adds `defaultStreams` (ADR 087). Rust still reads a file of version 1 to 4, and
 * returns it as version 5, so this build never sees an earlier version.
 */
export const SETTINGS_SCHEMA_VERSION = 5;

/**
 * Output container formats supported by export presets.
 * Closed set matching the Rust `Container` enum.
 */
export const PRESET_CONTAINERS = ["mp4", "mov", "mkv"] as const;

export type PresetContainer = (typeof PRESET_CONTAINERS)[number];

/**
 * Quality control strategies supported by export presets.
 * Closed set matching the Rust `QualityKind` enum, in its order.
 */
export const QUALITY_KINDS = ["crf", "cq", "bitrate", "qualityScale"] as const;

export type QualityKind = (typeof QUALITY_KINDS)[number];

/**
 * Preset quality configuration.
 *
 * On the Rust backend, `value` is an unsigned 32-bit integer (`u32`).
 * When `kind === "bitrate"`, `value` counts KILOBITS PER SECOND (kbps),
 * not bits per second.
 *
 * Valid ranges enforced by backend validation:
 * - crf: 0..=63 (lower is higher quality)
 * - cq: 1..=63 (the NVENC constant quality, written as `-cq <value> -b:v 0`)
 * - bitrate: 1..=200_000 (kilobits per second)
 * - qualityScale: 1..=100 (encoder-defined scale)
 */
export type PresetQuality = {
  kind: QualityKind;
  /**
   * Non-negative integer quality value.
   * When `kind` is "bitrate", this counts KILOBITS PER SECOND (kbps).
   */
  value: number;
};

/**
 * Output resolution setting for an export preset.
 * Either the literal "source" string to preserve source dimensions,
 * or an explicit width and height in pixels.
 */
export type PresetResolution = "source" | Resolution;

/**
 * Output frame rate setting for an export preset.
 * Either the literal "source" string to preserve source frame rate,
 * or an explicit positive rational rate.
 */
export type PresetFrameRate = "source" | Rational;

/**
 * Output audio channel layout options supported by export presets.
 * Closed set matching the Rust `AudioChannels` enum.
 */
export const AUDIO_CHANNEL_SETTINGS = ["source", "stereo", "mono"] as const;

export type PresetAudioChannels = (typeof AUDIO_CHANNEL_SETTINGS)[number];

/**
 * Output audio sample rate setting for an export preset.
 * Either the literal "source" string to preserve source sample rate,
 * or an explicit integer frequency in hertz (8000..=192000).
 */
export type PresetAudioSampleRate = "source" | number;

/**
 * One encoder option of a preset: a name, without its leading `-`, and its value.
 *
 * Rust writes it as two arguments, `-<name>:v <value>` or `-<name>:a <value>`, after the flags
 * it writes for that stream. `limits.ts` holds the rules each entry follows.
 */
export type PresetOption = {
  name: string;
  value: string;
};

/**
 * Single export preset definition matching the Rust `Preset` wire schema.
 */
export type Preset = {
  id: string;
  name: string;
  container: PresetContainer;
  /**
   * The streams that the switches of the export setup step start with for this preset (ADR
   * 087). The values are the closed set of the `streams` field of an export request
   * (`EXPORT_STREAMS`, ADR 036). Rust checks the value wherever it reads a preset (the settings
   * file, and the requests of an export, a preset test and a loudness measurement), but no plan
   * or command reads it. The export plan uses the top-level `streams` of the request, which can
   * differ: an `audioOnly` preset with the video turned on sends `defaultStreams: "audioOnly"`
   * and `streams: "videoAndAudio"`. The preset holds the settings of both streams whatever its
   * default.
   */
  defaultStreams: ExportStreams;
  videoEncoder: string;
  audioEncoder: string;
  /**
   * Target audio bitrate in kilobits per second (kbps), an integer from 8 to 1536.
   * Absent when using the audio encoder's default bitrate (ADR 023).
   */
  audioBitrate?: number;
  /**
   * Target audio sample rate in hertz, or "source" to preserve source sample rate.
   */
  audioSampleRate: PresetAudioSampleRate;
  /**
   * Target audio channel layout setting: "source", "stereo", or "mono".
   */
  audioChannels: PresetAudioChannels;
  /**
   * The gain the export applies to the joined audio, in TENTHS OF A DECIBEL: -10 is -1.0 dB.
   * An integer from -200 to 200. 0 adds no filter (ADR 054).
   */
  audioGainTenthsDb: number;
  /**
   * True when the export setup step turns its Adjust switch on for this preset (ADR 080). The
   * switch measures the audio of the export and fills a gain that brings the true peak to
   * -1 dBTP or below (ADR 061). It changes no command of an export or of a preset test.
   */
  adjustAudioGainByDefault: boolean;
  quality: PresetQuality;
  resolution: PresetResolution;
  frameRate: PresetFrameRate;
  /**
   * The pixel format of the output video, as ffmpeg names it, such as "yuv420p" or "p010le".
   */
  pixelFormat: string;
  /**
   * Encoder options of the video stream, in the order Rust writes them.
   */
  videoOptions: PresetOption[];
  /**
   * Encoder options of the audio stream, in the order Rust writes them.
   */
  audioOptions: PresetOption[];
};

/**
 * Application settings document stored at `<app_data>/settings.json` (schema version 5).
 *
 * `ffmpegPath` and `activePresetId` are absent when unset, never null.
 */
export type Settings = {
  schemaVersion: 5;
  /**
   * The compare-and-swap token Rust uses to refuse a save built on a document another
   * window or another copy of QuipClip has already replaced (ADR 013).
   *
   * A counter, not a format version: no value of it is invalid. It is REQUIRED here, so a
   * document without it is not a document this build wrote. Rust stores it as a `u32`, whose
   * whole range fits inside `Number.MAX_SAFE_INTEGER`, so it crosses as a plain number and
   * needs no canonical-string encoding.
   *
   * The value a document carries is the BASIS of the edit, never the value that will be
   * written. `save_settings` writes that value plus one and returns the document it wrote, so
   * the next save must start from the RETURNED document. Sending back the value that was sent
   * is refused with the `settingsConflict` code.
   */
  revision: number;
  ffmpegPath?: string;
  presets: Preset[];
  activePresetId?: string;
};

/**
 * Stable backend error codes returned by the Rust settings commands verbatim.
 */
export const BACKEND_SETTINGS_ERROR_CODES = [
  "appDataUnavailable",
  "readFailed",
  "permissionDenied",
  "writeFailed",
  "invalidJson",
  "invalidSettings",
  "unsafeSettingsValue",
  "futureSchemaVersion",
  "settingsUnreadable",
  "settingsConflict",
  "backupFailed",
  "invalidPath",
  "commandExecutionFailed",
] as const;

export type BackendSettingsErrorCode = (typeof BACKEND_SETTINGS_ERROR_CODES)[number];

/**
 * Frontend error codes generated by client-side operations such as dialog failures.
 */
export const FRONTEND_SETTINGS_ERROR_CODES = ["dialogFailed"] as const;

export type FrontendSettingsErrorCode = (typeof FRONTEND_SETTINGS_ERROR_CODES)[number];

/**
 * Complete set of settings error codes supported by the frontend,
 * including backend codes, frontend dialog codes, and the fallback code "unknown".
 */
export const SETTINGS_ERROR_CODES = [
  ...BACKEND_SETTINGS_ERROR_CODES,
  ...FRONTEND_SETTINGS_ERROR_CODES,
  "unknown",
] as const;

export type SettingsErrorCode = (typeof SETTINGS_ERROR_CODES)[number];

/**
 * Options for constructing a SettingsError instance.
 */
export type SettingsErrorOptions = {
  code: SettingsErrorCode;
  detail?: string;
  field?: string;
  value?: string;
  foundSchemaVersion?: number;
  supportedSchemaVersion?: number;
};

/**
 * Normalized error structure returned when settings operations fail.
 */
export class SettingsError extends Error {
  /** Stable semantic error code for localization and error classification. */
  readonly code: SettingsErrorCode;
  /** Optional raw diagnostic text from the operating system or Tauri rejection. */
  declare readonly detail?: string;
  /** Optional dotted field path identifying which property violated validation invariants. */
  declare readonly field?: string;
  /** Optional stringified value representing unsafe or rejected inputs. */
  declare readonly value?: string;
  /** Optional schema version number found in the document when rejected for future version. */
  declare readonly foundSchemaVersion?: number;
  /** Optional schema version number supported by this build. */
  declare readonly supportedSchemaVersion?: number;

  constructor(options: SettingsErrorOptions) {
    super(options.detail ? `${options.code}: ${options.detail}` : options.code);
    this.name = "SettingsError";
    this.code = options.code;
    if (options.detail !== undefined) {
      this.detail = options.detail;
    }
    if (options.field !== undefined) {
      this.field = options.field;
    }
    if (options.value !== undefined) {
      this.value = options.value;
    }
    if (options.foundSchemaVersion !== undefined) {
      this.foundSchemaVersion = options.foundSchemaVersion;
    }
    if (options.supportedSchemaVersion !== undefined) {
      this.supportedSchemaVersion = options.supportedSchemaVersion;
    }
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

/**
 * Result payload returned from a successful `load_settings` backend invocation.
 */
export type LoadSettingsResult = {
  settings: Settings;
  seeded: boolean;
};

/**
 * Lifecycle status of the settings store.
 */
export type SettingsStatus = "idle" | "loading" | "saving" | "ready" | "error";

/**
 * Public serializable state of the settings store.
 */
export type SettingsState = {
  /** Current lifecycle status. */
  status: SettingsStatus;
  /** Current loaded settings document, or null if uninitialized. */
  settings: Settings | null;
  /** Whether the settings document was seeded from defaults because no file existed. */
  seeded: boolean;
  /** Last error encountered during settings operations, or null if idle or ready. */
  error: SettingsError | null;
};

/**
 * Actions provided by the settings store.
 */
export type SettingsActions = {
  /**
   * Loads settings from the backend, seeding defaults in memory if no settings file exists yet.
   */
  loadSettings: () => Promise<LoadSettingsResult | null>;
  /**
   * Reads the settings when the store has no document, for a caller that needs one, such as the
   * open step of Export and the edited video of Save Subtitles (ADR 091). With a document, it does
   * nothing. While a read of `loadSettings` runs, it waits for that read and starts no second
   * read. It resolves when the read settles, also when the read failed: the store then holds the
   * error. It rejects only when the read rejects, which happens only when a listener of the store
   * throws.
   */
  loadSettingsIfMissing: () => Promise<void>;
  /**
   * Validates and saves updated settings to disk.
   */
  saveSettings: (settings: Settings) => Promise<Settings | null>;
  /**
   * Restores default presets over current library while preserving custom presets and configuration.
   */
  restoreDefaultPresets: () => Promise<Settings | null>;
  /**
   * Moves any damaged settings file aside and writes fresh default seed presets.
   */
  resetSettings: () => Promise<Settings | null>;
  /**
   * Takes a document that another window wrote (`settings:changed`). A document that is not
   * newer than the last confirmed one changes nothing. A newer one becomes the confirmed
   * document, and it shows at once unless a request of this store is in flight, which then
   * shows it when it settles.
   */
  adoptExternal: (settings: Settings) => void;
  /**
   * Reports an error to the settings store.
   */
  reportError: (error: unknown) => void;
  /**
   * Resets the store back to its initial idle state.
   */
  reset: () => void;
};

/**
 * Combined type of the settings store state and actions.
 */
export type SettingsStoreState = SettingsState & SettingsActions;
