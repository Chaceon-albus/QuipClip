/**
 * Pure preset library controller for the export preset library dialog.
 *
 * The repository has no jsdom and no `@testing-library`, so all dialog logic lives in a
 * tested `.ts` module and the paired `.tsx` view contains only `view.x ? A : B`. This
 * controller is the tested module for the preset library screen.
 *
 * It is DELIBERATELY THINNER than `LanguageMenuController`. The settings store already owns
 * the serialized write queue, the optimistic display state, and the rollback anchor (see
 * `src/features/settings/store.ts`). Adding a second queue, a second monotonic request id, or
 * a second rollback anchor here would mean two systems racing to own one file -- a bug, not
 * redundancy. This controller owns exactly one thing the store cannot know: the unsaved
 * draft. Everything else it reads from the settings document and writes through the store's
 * `saveSettings` action.
 */

import {
  formatAudioGainField,
  parseAudioGainField,
} from "@/features/settings/audioGain";
import {
  importOptionsText,
  renderOptionsText,
  type OptionSyntaxError,
  type OptionSyntaxNote,
} from "@/features/settings/ffmpegOptionSyntax";
import {
  addPreset as addPresetToDocument,
  createPresetDraft,
  DEFAULT_CUSTOM_FRAME_RATE,
  DEFAULT_CUSTOM_RESOLUTION,
  deletePreset as deletePresetFromDocument,
  setActivePreset,
  updatePreset,
  withAudioEncoder,
} from "@/features/settings/presetDocument";
import {
  canAddPreset,
  defaultQualityValue,
  validatePresetFields,
  type PresetFieldIssue,
} from "@/features/settings/limits";
import {
  nextFreeCopyName,
  nextFreePresetName,
  type CopyNameForms,
  type PresetNameForms,
} from "@/features/settings/presetNaming";
// Import the store MODULE directly, never the "@/features/settings" barrel. The barrel also
// re-exports "./client", whose `saveSettings` is the raw IPC call that bypasses the store's
// serialized write queue (ADR 013). Taking that export by mistake would let this controller's
// whole-document writes race the store's own writes and silently revert the settings file.
import { settingsStore } from "@/features/settings/store";
import type { ExportStreams } from "@/features/export/types";
import type {
  Preset,
  PresetAudioChannels,
  PresetAudioSampleRate,
  PresetContainer,
  QualityKind,
  Settings,
} from "@/features/settings/types";
import {
  frameRateChoiceValue,
  frameRateFromChoice,
  OUTPUT_CUSTOM_VALUE,
  OUTPUT_SOURCE_VALUE,
  PIXEL_FORMAT_CUSTOM_VALUE,
  resolutionChoiceValue,
  resolutionFromChoice,
} from "@/features/settings/videoOutputChoices";

/**
 * Sentinel value for the "custom encoder" choice in an encoder `<Select>`.
 *
 * MUST NOT be a value `isValidEncoderName` accepts (guarded by a test in
 * `presetLibraryController.test.ts`): if it were, choosing "custom" from the list would be
 * indistinguishable from the user typing this exact literal string as a real encoder name.
 */
export const CUSTOM_ENCODER_VALUE = "__custom__";

/**
 * Parses raw text from a numeric input into an integer, or `NaN` when the field is blank or
 * the text does not parse to a whole number.
 *
 * `Number("")` and `Number("   ")` both evaluate to `0` in JavaScript, which would let an
 * emptied field masquerade as a real, in-range value -- crf 0 is a valid CRF. Checking for a
 * blank string BEFORE calling `Number` is what keeps a cleared field from silently becoming a
 * valid 0. It is also what keeps the field clearable at all: writing 0 back into a controlled
 * input re-renders its value as "0", so the next keystroke reads "0" followed by the typed
 * digit instead of replacing it. Storing `NaN` instead renders as an empty string, which a new
 * keystroke replaces cleanly.
 *
 * Every field this parses -- quality, resolution, frame rate -- is an integer on the wire
 * (Rust reads each as a bounded integer), so a fractional value such as "1.5" is exactly as
 * invalid as blank or non-numeric text and also maps to `NaN`, not to the literal fraction.
 *
 * `NaN` is never a safe integer (`Number.isSafeInteger(NaN) === false`), so
 * `validatePresetFields` reports `notInteger` for it, `canSave` becomes false, and the user
 * sees why -- rather than the field silently accepting an out-of-range or wrong value.
 */
function parseNumericField(raw: string): number {
  if (raw.trim() === "") {
    return Number.NaN;
  }
  const parsed = Number(raw);
  return Number.isInteger(parsed) ? parsed : Number.NaN;
}

/**
 * Deep-copies a preset so mutating the copy never alters the stored preset.
 *
 * A shallow `{ ...preset }` shares `quality`, `resolution`, `frameRate`, and the two option
 * lists with the stored document, because those fields are themselves objects (except when
 * `resolution` or `frameRate` holds the literal string "source"). Writing
 * `draft.quality.value = 63` on a shallow copy would mutate the settings document in place.
 */
function clonePreset(preset: Preset): Preset {
  return {
    ...preset,
    quality: { ...preset.quality },
    resolution: preset.resolution === "source" ? "source" : { ...preset.resolution },
    frameRate: preset.frameRate === "source" ? "source" : { ...preset.frameRate },
    videoOptions: preset.videoOptions.map((option) => ({ ...option })),
    audioOptions: preset.audioOptions.map((option) => ({ ...option })),
  };
}

/**
 * Snapshot of preset library state for the view layer to render.
 */
export type PresetLibraryView = {
  presets: Preset[];
  selectedPresetId: string | null;
  activePresetId: string | null;
  draft: Preset | null;
  dirty: boolean;
  issues: PresetFieldIssue[];
  canAdd: boolean;
  canSave: boolean;
  pending: boolean;

  /**
   * Whether a settings document is available. False while the store has not loaded yet, which
   * lets the view tell "still loading" apart from "no presets" and keep Add disabled instead
   * of enabled-but-silently-refusing.
   */
  ready: boolean;

  /**
   * Whether the user explicitly chose the "custom" option for the video encoder. This is
   * controller state, NOT derived from the draft: a preset whose stored encoder simply is not
   * in the probe list is a normal unavailable option, not custom. Reset to false whenever a
   * different draft is loaded.
   */
  videoEncoderIsCustom: boolean;

  /** Same as `videoEncoderIsCustom`, for the audio encoder. */
  audioEncoderIsCustom: boolean;

  /**
   * The value of the resolution `<Select>`: `OUTPUT_SOURCE_VALUE`, the value of one of the
   * `RESOLUTION_CHOICES`, or `OUTPUT_CUSTOM_VALUE`. The view shows the width and height inputs
   * only for `OUTPUT_CUSTOM_VALUE`.
   *
   * A loaded draft maps its stored resolution through `resolutionChoiceValue`, so a size that
   * matches a choice selects that choice. After the user chooses "custom" or types in an input,
   * the value stays `OUTPUT_CUSTOM_VALUE` until the user chooses another option or a different
   * draft loads, even when the typed size matches a choice. Otherwise the inputs would close
   * while the user types in them.
   */
  resolutionChoice: string;

  /**
   * The value of the frame rate `<Select>`: `OUTPUT_SOURCE_VALUE`, the value of one of the
   * `FRAME_RATE_CHOICES`, or `OUTPUT_CUSTOM_VALUE`. It follows the rules of
   * `resolutionChoice`, with `frameRateChoiceValue` for the mapping.
   */
  frameRateChoice: string;

  /**
   * Whether the user explicitly chose "custom" in the pixel format `<Select>`, which opens a
   * text field. It follows the rules of `videoEncoderIsCustom`: a stored format that is not one
   * of the `PIXEL_FORMAT_CHOICES` is an ordinary option of the list, not custom.
   */
  pixelFormatIsCustom: boolean;

  /**
   * The value of the pixel format `<Select>`: `PIXEL_FORMAT_CUSTOM_VALUE` while
   * `pixelFormatIsCustom` is true, else the stored format of the draft.
   */
  pixelFormatChoice: string;

  /**
   * The text of the extra parameters field. A loaded draft shows the canonical text of its
   * option lists (`renderOptionsText`). The user edits it, and `applyOptionsText` imports it.
   */
  optionsText: string;

  /**
   * True while `optionsText` holds an edit that is not imported yet. The draft is then dirty,
   * and a save imports the text first.
   */
  optionsTextPending: boolean;

  /** The errors of the last import that failed. Empty after an edit of the text. */
  optionsErrors: OptionSyntaxError[];

  /** The notes of the last import that succeeded. Empty after an edit of the text. */
  optionsNotes: OptionSyntaxNote[];

  /**
   * The value of the audio gain input (ADR 054). A loaded draft shows its gain in decibels
   * (`formatAudioGainField`). After an edit, it is the value that the input reported, until a
   * draft loads again (a select, a cancel, a sync, a restore) or the selected preset is deleted.
   * The draft stores the gain that the value gives (`parseAudioGainField`), but the input never
   * shows that number, so a value that is not valid, such as "-15.97" or "1.0000000000000001",
   * stays as the user typed it, with its error under the field.
   *
   * Text that is not a number yet, such as "-" or "1.", reaches the controller as "", the value
   * that a number input reports for it. The input keeps its visible text, because React compares
   * that "" with the value of the input, and the two are equal.
   */
  audioGainText: string;
};

/**
 * Options for configuring a `PresetLibraryController` instance.
 *
 * Every collaborator is an optional injected function. Its production default is resolved at
 * call time from the settings store singleton, so a stale reference is never captured.
 */
export interface PresetLibraryControllerOptions {
  /**
   * Reads the current settings document. Defaults to the settings store's current state.
   * Returns `null` before the store has loaded.
   */
  getSettings?: () => Settings | null;

  /**
   * Persists a whole settings document through the store's serialized write queue.
   * Defaults to `settingsStore.getState().saveSettings`. Resolves `null` on failure; never
   * rejects.
   */
  saveSettings?: (settings: Settings) => Promise<Settings | null>;

  /**
   * Restores the built-in presets (the seeds of ADR 013). Defaults to
   * `settingsStore.getState().restoreDefaultPresets`. Resolves `null` on failure; never
   * rejects.
   */
  restoreDefaultPresets?: () => Promise<Settings | null>;

  /**
   * Generates an id for a newly created preset. Defaults to `crypto.randomUUID`.
   */
  generateId?: () => string;

  /**
   * Callback invoked with the latest view whenever it changes while the controller is active.
   */
  onChange?: (view: PresetLibraryView) => void;
}

/**
 * Controller managing the export preset library dialog: selection, the unsaved draft, and the
 * writes that commit a draft to the settings document.
 *
 * STALE-BASE HAZARD: `restoreDefaultPresets` publishes its restored document only after the
 * IPC call resolves, unlike `saveSettings`, which the store applies optimistically. A write
 * action (`saveDraft`, `addPreset`, `duplicatePreset`, `deletePreset`, `setActive`) called
 * WHILE a restore is in flight would compute its next document from the pre-restore library
 * and could overwrite the restore on disk. The view MUST disable every write action while
 * `view.pending` is true; `pending` is exposed on the view for exactly this purpose.
 */
export class PresetLibraryController {
  private readonly getSettingsFn: () => Settings | null;
  private readonly saveSettingsFn: (settings: Settings) => Promise<Settings | null>;
  private readonly restoreDefaultPresetsFn: () => Promise<Settings | null>;
  private readonly generateIdFn: () => string;
  private readonly onChange?: (view: PresetLibraryView) => void;

  private active = true;
  private needsNotify = false;
  private pendingCount = 0;

  private selectedPresetId: string | null = null;
  private draft: Preset | null = null;
  private dirty = false;
  private issues: PresetFieldIssue[] = [];

  // Controller state, not derived from the draft: see `PresetLibraryView.videoEncoderIsCustom`.
  private videoEncoderIsCustom = false;
  private audioEncoderIsCustom = false;

  // True after the user chose "custom" or typed in a custom input. See
  // `PresetLibraryView.resolutionChoice`.
  private resolutionIsCustom = false;
  private frameRateIsCustom = false;

  // Controller state, not derived from the draft: see `PresetLibraryView.pixelFormatIsCustom`.
  private pixelFormatIsCustom = false;

  // The extra parameters field. See `PresetLibraryView.optionsText` and the fields after it.
  private optionsText = "";
  private optionsTextPending = false;
  private optionsErrors: OptionSyntaxError[] = [];
  private optionsNotes: OptionSyntaxNote[] = [];

  // The typed text of the audio gain input, or null until the user edits it: see
  // `PresetLibraryView.audioGainText`.
  private audioGainText: string | null = null;

  constructor(options: PresetLibraryControllerOptions = {}) {
    this.getSettingsFn =
      options.getSettings ?? (() => settingsStore.getState().settings);
    this.saveSettingsFn =
      options.saveSettings ?? ((next) => settingsStore.getState().saveSettings(next));
    this.restoreDefaultPresetsFn =
      options.restoreDefaultPresets ??
      (() => settingsStore.getState().restoreDefaultPresets());
    this.generateIdFn = options.generateId ?? (() => crypto.randomUUID());
    this.onChange = options.onChange;
  }

  /**
   * Builds the current view snapshot for the UI to render.
   */
  getView(): PresetLibraryView {
    const settings = this.getSettingsFn();
    const presets = settings?.presets ?? [];
    return {
      presets,
      selectedPresetId: this.selectedPresetId,
      activePresetId: settings?.activePresetId ?? null,
      draft: this.draft,
      dirty: this.dirty,
      issues: this.issues,
      canAdd: canAddPreset(presets.length),
      // A text that failed its import blocks the save until the user edits it, because the
      // save would import it again and fail again.
      canSave:
        this.dirty && this.issues.length === 0 && this.optionsErrors.length === 0,
      pending: this.pendingCount > 0,
      ready: settings !== null,
      videoEncoderIsCustom: this.videoEncoderIsCustom,
      audioEncoderIsCustom: this.audioEncoderIsCustom,
      resolutionChoice: !this.draft
        ? OUTPUT_SOURCE_VALUE
        : this.resolutionIsCustom
          ? OUTPUT_CUSTOM_VALUE
          : resolutionChoiceValue(this.draft.resolution),
      frameRateChoice: !this.draft
        ? OUTPUT_SOURCE_VALUE
        : this.frameRateIsCustom
          ? OUTPUT_CUSTOM_VALUE
          : frameRateChoiceValue(this.draft.frameRate),
      pixelFormatIsCustom: this.pixelFormatIsCustom,
      pixelFormatChoice: this.pixelFormatIsCustom
        ? PIXEL_FORMAT_CUSTOM_VALUE
        : (this.draft?.pixelFormat ?? ""),
      optionsText: this.optionsText,
      optionsTextPending: this.optionsTextPending,
      optionsErrors: this.optionsErrors,
      optionsNotes: this.optionsNotes,
      audioGainText:
        this.audioGainText ??
        (this.draft ? formatAudioGainField(this.draft.audioGainTenthsDb) : ""),
    };
  }

  /**
   * Sets the selection and loads a fresh COPY of that preset as the draft, with `dirty` set to
   * false. This DISCARDS an unsaved draft without warning: the view exposes `dirty` so the
   * interface can ask the user to confirm before calling `select` on top of an edit in
   * progress.
   *
   * Passing `null` clears the selection and the draft.
   */
  select(id: string | null): void {
    this.selectedPresetId = id;
    this.loadDraftFrom(this.getSettingsFn(), id);
    this.notify();
  }

  /**
   * Merges `patch` into the current draft, recomputes `issues`, and marks the draft dirty.
   * No-op when there is no draft.
   */
  updateDraft(patch: Partial<Preset>): void {
    if (!this.draft) {
      return;
    }
    this.draft = { ...this.draft, ...patch };
    this.issues = validatePresetFields(this.draft);
    this.dirty = true;
    this.notify();
  }

  /**
   * Sets the draft's display name to `raw`, verbatim. No-op when there is no draft.
   */
  setName(raw: string): void {
    this.updateDraft({ name: raw });
  }

  /**
   * Sets the draft's output container. No-op when there is no draft.
   */
  setContainer(container: PresetContainer): void {
    this.updateDraft({ container });
  }

  /**
   * Sets the streams that the export setup step starts with for the draft (ADR 087). The draft
   * keeps the settings of both streams: the step can turn on a stream that the default leaves
   * off, and the export then encodes it with those settings. The exception is a copy of the
   * source audio (ADR 048), which applies none of the audio settings.
   *
   * No-op when there is no draft.
   */
  setDefaultStreams(defaultStreams: ExportStreams): void {
    this.updateDraft({ defaultStreams });
  }

  /**
   * Handles a selection from an encoder `<Select>`.
   *
   * When `value` is `CUSTOM_ENCODER_VALUE`, this sets the matching `*IsCustom` flag and
   * leaves the stored encoder name UNCHANGED, so the free-text field that then opens is
   * pre-filled with whatever the preset already had. Otherwise it clears the flag and stores
   * `value` as the encoder name.
   *
   * No-op when there is no draft.
   */
  chooseEncoder(kind: "video" | "audio", value: string): void {
    if (!this.draft) {
      return;
    }
    if (value === CUSTOM_ENCODER_VALUE) {
      if (kind === "video") {
        this.videoEncoderIsCustom = true;
      } else {
        this.audioEncoderIsCustom = true;
      }
      // Nothing in the preset itself changed, but the method still recomputes issues and
      // marks the draft dirty, matching every other draft-editing method here.
      this.updateDraft({});
      return;
    }
    if (kind === "video") {
      this.videoEncoderIsCustom = false;
      this.updateDraft({ videoEncoder: value });
    } else {
      this.audioEncoderIsCustom = false;
      this.applyAudioEncoder(value);
    }
  }

  /**
   * Sets the draft's encoder name from the custom free-text field, verbatim.
   *
   * Does NOT trim `raw`. `validatePresetFields` rejects a padded name as a `charset` failure,
   * and trimming here would hide that from the user while Rust would still reject it.
   *
   * Does NOT apply the lossless encoder rule: typing free-text names must not clear or set
   * `audioBitrate` on intermediate keystrokes. Only `chooseEncoder` applies that rule.
   *
   * No-op when there is no draft.
   */
  setEncoderName(kind: "video" | "audio", raw: string): void {
    if (kind === "video") {
      this.updateDraft({ videoEncoder: raw });
    } else {
      this.updateDraft({ audioEncoder: raw });
    }
  }

  /**
   * Applies an audio encoder change to the draft, enforcing the lossless vs. lossy bitrate
   * rules of ADR 023 through `withAudioEncoder`: a lossless encoder removes `audioBitrate`, and
   * a change from a lossless encoder to a lossy one, with no bitrate stored, sets
   * `DEFAULT_AUDIO_BITRATE_KBPS`.
   */
  private applyAudioEncoder(newEncoder: string): void {
    if (!this.draft) {
      return;
    }
    this.draft = withAudioEncoder(this.draft, newEncoder);
    this.issues = validatePresetFields(this.draft);
    this.dirty = true;
    this.notify();
  }

  /**
   * Sets the draft's audio bitrate in kbps, or null for encoder default.
   *
   * Setting null removes the `audioBitrate` key completely rather than storing `undefined`
   * or `null`, matching the wire contract where an absent key means encoder default (ADR 023).
   *
   * No-op when there is no draft.
   */
  setAudioBitrate(value: number | null): void {
    if (!this.draft) {
      return;
    }
    const nextDraft: Preset = { ...this.draft };
    if (value === null) {
      delete nextDraft.audioBitrate;
    } else {
      nextDraft.audioBitrate = value;
    }
    this.draft = nextDraft;
    this.issues = validatePresetFields(this.draft);
    this.dirty = true;
    this.notify();
  }

  /**
   * Sets the draft's audio sample rate ("source" or numeric frequency in Hz).
   *
   * No-op when there is no draft.
   */
  setAudioSampleRate(value: PresetAudioSampleRate): void {
    this.updateDraft({ audioSampleRate: value });
  }

  /**
   * Sets the draft's audio channel layout ("source", "stereo", or "mono").
   *
   * No-op when there is no draft.
   */
  setAudioChannels(value: PresetAudioChannels): void {
    this.updateDraft({ audioChannels: value });
  }

  /**
   * Sets whether the export setup step turns its Adjust switch on for the draft (ADR 080).
   *
   * No-op when there is no draft.
   */
  setAdjustAudioGainByDefault(on: boolean): void {
    this.updateDraft({ adjustAudioGainByDefault: on });
  }

  /**
   * Keeps `raw` from the audio gain input as the text of the input (`audioGainText`), parses it
   * in decibels, and stores the result in tenths of a decibel (see `parseAudioGainField`).
   *
   * No-op when there is no draft.
   */
  updateAudioGain(raw: string): void {
    if (!this.draft) {
      return;
    }
    this.audioGainText = raw;
    this.updateDraft({ audioGainTenthsDb: parseAudioGainField(raw) });
  }

  /**
   * Sets the draft's quality kind and REPLACES its numeric value with that kind's default
   * (`defaultQualityValue`). Carrying the old number across kinds would turn a crf of 20 into
   * 20 kbit/s, or a bitrate of 8000 into a crf far out of range that the user would have to
   * clear by hand.
   *
   * No-op when there is no draft.
   */
  setQualityKind(kind: QualityKind): void {
    this.updateDraft({ quality: { kind, value: defaultQualityValue(kind) } });
  }

  /**
   * Parses `raw` from the quality value input and stores the result.
   *
   * A blank or unparseable `raw` stores `NaN` rather than coercing to 0 (see
   * `parseNumericField`), so an emptied field reports `notInteger` and disables Save instead
   * of silently becoming a valid CRF 0.
   *
   * No-op when there is no draft.
   */
  updateQualityValue(raw: string): void {
    if (!this.draft) {
      return;
    }
    this.updateDraft({
      quality: { kind: this.draft.quality.kind, value: parseNumericField(raw) },
    });
  }

  /**
   * Handles a selection from the resolution `<Select>`.
   *
   * - `OUTPUT_SOURCE_VALUE` writes the literal string "source".
   * - A value of `RESOLUTION_CHOICES` writes the exact size of that choice.
   * - `OUTPUT_CUSTOM_VALUE` opens the width and height inputs. It writes
   *   `DEFAULT_CUSTOM_RESOLUTION` when the draft holds "source". Otherwise it keeps the stored
   *   size, so the inputs start from the size that was selected.
   *
   * An unknown value changes nothing. No-op when there is no draft.
   */
  chooseResolution(value: string): void {
    if (!this.draft) {
      return;
    }
    if (value === OUTPUT_CUSTOM_VALUE) {
      this.resolutionIsCustom = true;
      // As in `chooseEncoder`, the method marks the draft dirty even when the size stays.
      this.updateDraft(
        this.draft.resolution === "source"
          ? { resolution: { ...DEFAULT_CUSTOM_RESOLUTION } }
          : {},
      );
      return;
    }
    const resolution = resolutionFromChoice(value);
    if (resolution === null) {
      return;
    }
    this.resolutionIsCustom = false;
    this.updateDraft({ resolution });
  }

  /**
   * Parses `raw` from a custom resolution field (width or height) and stores the result,
   * carrying the other dimension through unchanged. Falls back to `DEFAULT_CUSTOM_RESOLUTION`
   * for the dimension it carries through when the draft's resolution is still "source".
   *
   * Keeps the `<Select>` on "custom", so the inputs stay open when the typed size matches one
   * of the choices (see `PresetLibraryView.resolutionChoice`).
   *
   * A blank or unparseable `raw` stores `NaN` (see `parseNumericField`), never 0.
   *
   * No-op when there is no draft.
   */
  updateResolutionField(field: "w" | "h", raw: string): void {
    if (!this.draft) {
      return;
    }
    const base =
      this.draft.resolution === "source"
        ? DEFAULT_CUSTOM_RESOLUTION
        : this.draft.resolution;
    this.resolutionIsCustom = true;
    this.updateDraft({ resolution: { ...base, [field]: parseNumericField(raw) } });
  }

  /**
   * Handles a selection from the frame rate `<Select>`. It follows the rules of
   * `chooseResolution`: a value of `FRAME_RATE_CHOICES` writes the exact rational of that
   * choice, and `OUTPUT_CUSTOM_VALUE` writes `DEFAULT_CUSTOM_FRAME_RATE` only over "source".
   * "Custom" after 29.97 thus shows 30000 and 1001 in the inputs.
   *
   * An unknown value changes nothing. No-op when there is no draft.
   */
  chooseFrameRate(value: string): void {
    if (!this.draft) {
      return;
    }
    if (value === OUTPUT_CUSTOM_VALUE) {
      this.frameRateIsCustom = true;
      // As in `chooseEncoder`, the method marks the draft dirty even when the rate stays.
      this.updateDraft(
        this.draft.frameRate === "source"
          ? { frameRate: { ...DEFAULT_CUSTOM_FRAME_RATE } }
          : {},
      );
      return;
    }
    const frameRate = frameRateFromChoice(value);
    if (frameRate === null) {
      return;
    }
    this.frameRateIsCustom = false;
    this.updateDraft({ frameRate });
  }

  /**
   * Parses `raw` from a custom frame rate field (numerator or denominator) and stores the
   * result, carrying the other component through unchanged. Falls back to
   * `DEFAULT_CUSTOM_FRAME_RATE` for the component it carries through when the draft's frame
   * rate is still "source".
   *
   * Keeps the `<Select>` on "custom", as `updateResolutionField` does.
   *
   * A blank or unparseable `raw` stores `NaN` (see `parseNumericField`), never 0.
   *
   * No-op when there is no draft.
   */
  updateFrameRateField(field: "n" | "d", raw: string): void {
    if (!this.draft) {
      return;
    }
    const base =
      this.draft.frameRate === "source"
        ? DEFAULT_CUSTOM_FRAME_RATE
        : this.draft.frameRate;
    this.frameRateIsCustom = true;
    this.updateDraft({ frameRate: { ...base, [field]: parseNumericField(raw) } });
  }

  /**
   * Handles a selection from the pixel format `<Select>`. It follows the rules of
   * `chooseEncoder`: `PIXEL_FORMAT_CUSTOM_VALUE` opens the text field and keeps the stored
   * format, so the field starts from it. Any other value is stored as the format.
   *
   * No-op when there is no draft.
   */
  choosePixelFormat(value: string): void {
    if (!this.draft) {
      return;
    }
    if (value === PIXEL_FORMAT_CUSTOM_VALUE) {
      this.pixelFormatIsCustom = true;
      // As in `chooseEncoder`, the method marks the draft dirty even when the format stays.
      this.updateDraft({});
      return;
    }
    this.pixelFormatIsCustom = false;
    this.updateDraft({ pixelFormat: value });
  }

  /**
   * Sets the draft's pixel format from the custom text field, verbatim. It does not trim or
   * lower the text, for the reason `setEncoderName` gives: `validatePresetFields` reports the
   * text as it is, and Rust would refuse it as it is.
   *
   * No-op when there is no draft.
   */
  setPixelFormatName(raw: string): void {
    this.updateDraft({ pixelFormat: raw });
  }

  /**
   * Sets the text of the extra parameters field, verbatim, and marks the draft dirty. The text
   * changes no field until `applyOptionsText` imports it. The errors and the notes of the last
   * import no longer describe the text, so they clear.
   *
   * No-op when there is no draft.
   */
  setOptionsText(raw: string): void {
    if (!this.draft) {
      return;
    }
    this.optionsText = raw;
    this.optionsTextPending = true;
    this.optionsErrors = [];
    this.optionsNotes = [];
    this.dirty = true;
    this.notify();
  }

  /**
   * Imports the text of the extra parameters field into the draft (`importOptionsText`).
   *
   * On success, the option lists of the draft and the fields that the text names take the
   * imported values, the text becomes the canonical text of the new lists, and the notes of
   * the import show. A flag such as `-crf` therefore leaves the text and shows in its field.
   * On failure, the draft does not change, and the errors show.
   *
   * Returns true when the draft holds the text afterwards, which is also the case when no
   * text was pending. No-op that returns false when there is no draft.
   */
  applyOptionsText(): boolean {
    if (!this.draft) {
      return false;
    }
    if (!this.optionsTextPending) {
      return true;
    }
    const result = importOptionsText(this.optionsText, this.draft);
    if (!result.ok) {
      this.optionsErrors = result.errors;
      this.optionsNotes = [];
      this.notify();
      return false;
    }
    this.draft = result.preset;
    this.issues = validatePresetFields(this.draft);
    this.dirty = true;
    this.optionsText = renderOptionsText(this.draft);
    this.optionsTextPending = false;
    this.optionsErrors = [];
    this.optionsNotes = result.notes;
    this.notify();
    return true;
  }

  /**
   * Writes the current draft to the settings document, using `updatePreset` when the draft id
   * already exists in the document and `addPreset` when it does not.
   *
   * A pending text of the extra parameters field is imported first (`applyOptionsText`), so
   * the save holds what the field shows.
   *
   * Performs no IPC and returns `false` when there is no draft, when the draft is not dirty,
   * when the import of a pending text fails, when `issues` is non-empty, or when the settings
   * document has not loaded yet. Clears
   * `dirty` only when the write succeeds AND `this.draft` is still the draft this call
   * started with; a `null` result from `saveSettings` (the store's failure signal) leaves
   * `dirty` true so the user's edit is not lost.
   *
   * The identity check guards against a stale completion: the user can `select` a different
   * preset (or keep typing into it) while this write is in flight, and a `dirty` clear that
   * belongs to the OLD draft must never land on that unrelated, still-unsaved draft (RULE 3).
   * `LanguageMenuController` guards its analogous race with a monotonic request id; this
   * controller only ever has one draft at a time, so comparing draft identity is enough --
   * a second request-id counter here would duplicate state the settings store already owns.
   */
  async saveDraft(): Promise<boolean> {
    if (
      !this.draft ||
      !this.dirty ||
      !this.applyOptionsText() ||
      this.issues.length > 0
    ) {
      return false;
    }
    const settings = this.getSettingsFn();
    if (!settings) {
      return false;
    }

    const draft = this.draft;
    const exists = settings.presets.some((preset) => preset.id === draft.id);
    const next = exists
      ? updatePreset(settings, draft)
      : addPresetToDocument(settings, draft);

    this.pendingCount++;
    this.notify();
    let saved: Settings | null;
    try {
      saved = await this.saveSettingsFn(next);
    } finally {
      this.pendingCount--;
    }

    if (saved === null) {
      this.notify();
      return false;
    }

    // Text typed into the extra parameters field while the write ran is not in the write, and
    // it does not replace `this.draft`, so the identity check alone would miss it.
    if (this.draft === draft && !this.optionsTextPending) {
      this.dirty = false;
    }
    this.notify();
    return true;
  }

  /**
   * Saves the draft before the user leaves it: for a switch to another preset, or for a close
   * of the Settings window.
   *
   * Resolves true only when the write succeeded AND no unsaved edit remains, so the caller can
   * leave without losing work. An edit made while the write was in flight is not in the write,
   * so `saveDraft` keeps `dirty` true for it. This method then resolves false, and the caller
   * stays on the draft. When `saveDraft` refuses or fails, this method resolves false too.
   */
  async saveDraftBeforeLeaving(): Promise<boolean> {
    const saved = await this.saveDraft();
    return saved && !this.dirty;
  }

  /**
   * Reloads the draft from the stored document, discarding unsaved edits, and clears `dirty`.
   */
  cancelDraft(): void {
    this.loadDraftFrom(this.getSettingsFn(), this.selectedPresetId);
    this.notify();
  }

  /**
   * Creates a new preset, writes it, and selects it on success.
   *
   * The name is the first free name among `names.base`, `names.numbered(2)`, ... in the
   * document this call writes (see `nextFreePresetName`). The forms are PARAMETERS: this
   * controller must not import i18next, so the component passes already-translated text. The
   * stored name is then user data and is never translated again (ADR 013).
   *
   * Resolves the id of the new preset when the write succeeded and the new preset is now
   * selected, so the view can move the focus to its name. Resolves null otherwise.
   *
   * Refuses and performs no IPC when the settings document has not loaded, when
   * `canAddPreset` is false for the current preset count, or when the draft holds an unsaved
   * edit. Selecting the new preset would discard that edit, so the view must settle the draft
   * first, through the unsaved-changes prompt.
   */
  async addPreset(names: PresetNameForms): Promise<string | null> {
    const settings = this.getSettingsFn();
    if (!settings || !canAddPreset(settings.presets.length) || this.dirty) {
      return null;
    }

    const name = nextFreePresetName(
      settings.presets.map((preset) => preset.name),
      names.base,
      names.numbered,
    );
    return this.writeNewPreset(settings, createPresetDraft(this.generateIdFn(), name));
  }

  /**
   * Creates a copy of the STORED preset with `id`, writes it, and selects the copy on success.
   *
   * The copy is a deep copy (`clonePreset`) with a new id from the id generator, so it shares
   * no object with the source, and its id is unique in the document (ADR 013). It goes to the
   * end of the library, as a new preset does. Its name is the first free name among
   * `names.base`, `names.numbered(2)`, ..., each with the stored name of the source in its
   * `PRESET_NAME_SLOT` (see `nextFreeCopyName`).
   *
   * Resolves the id of the copy when the write succeeded and the copy is now selected.
   * Resolves null otherwise.
   *
   * Refuses and performs no IPC when the settings document has not loaded, when
   * `canAddPreset` is false, when no preset has `id`, or when the draft holds an unsaved edit.
   * The last rule has two reasons. The copy is made from the stored preset, so a copy made
   * while the draft is dirty would not contain the edit on screen. And selecting the copy
   * would discard that edit.
   */
  async duplicatePreset(id: string, names: CopyNameForms): Promise<string | null> {
    const settings = this.getSettingsFn();
    if (!settings || !canAddPreset(settings.presets.length) || this.dirty) {
      return null;
    }
    const source = settings.presets.find((preset) => preset.id === id);
    if (source === undefined) {
      return null;
    }

    const name = nextFreeCopyName(
      settings.presets.map((preset) => preset.name),
      source.name,
      names,
    );
    const copy: Preset = { ...clonePreset(source), id: this.generateIdFn(), name };
    return this.writeNewPreset(settings, copy);
  }

  /**
   * Deletes the preset with `id` by delegating to `deletePreset` from `presetDocument.ts`,
   * which repairs a dangling `activePresetId` (RULE 2). This never reimplements the removal:
   * Rust rejects a dangling `activePresetId` with `UnknownActivePreset`, which would make
   * every later save fail until the application restarts.
   *
   * Clears the selection and the draft only when the deleted preset was the selected one.
   */
  async deletePreset(id: string): Promise<boolean> {
    const settings = this.getSettingsFn();
    if (!settings) {
      return false;
    }

    const next = deletePresetFromDocument(settings, id);

    this.pendingCount++;
    this.notify();
    let saved: Settings | null;
    try {
      saved = await this.saveSettingsFn(next);
    } finally {
      this.pendingCount--;
    }

    if (saved === null) {
      this.notify();
      return false;
    }

    if (this.selectedPresetId === id) {
      this.selectedPresetId = null;
      this.draft = null;
      this.dirty = false;
      this.issues = [];
      this.audioGainText = null;
    }
    this.notify();
    return true;
  }

  /**
   * Sets the active preset id and writes the resulting document.
   */
  async setActive(id: string): Promise<boolean> {
    const settings = this.getSettingsFn();
    if (!settings) {
      return false;
    }

    const next = setActivePreset(settings, id);

    this.pendingCount++;
    this.notify();
    let saved: Settings | null;
    try {
      saved = await this.saveSettingsFn(next);
    } finally {
      this.pendingCount--;
    }
    this.notify();
    return saved !== null;
  }

  /**
   * Restores the built-in presets (the seeds of ADR 013). The interface calls this "Restore
   * Built-in Presets", and keeps "default" for the default (active) preset.
   *
   * RULE 1: this calls ONLY the injected `restoreDefaultPresets`. It NEVER builds a settings
   * document here and NEVER calls `saveSettings`. Rust already preserves `ffmpegPath` and
   * merges the built-in seeds into the existing library by id; rebuilding the document in this
   * controller and writing it would be exactly how a user's ffmpeg path gets silently erased.
   */
  async restoreDefaults(): Promise<boolean> {
    this.pendingCount++;
    this.notify();
    let restored: Settings | null;
    try {
      restored = await this.restoreDefaultPresetsFn();
    } finally {
      this.pendingCount--;
    }

    if (restored === null) {
      this.notify();
      return false;
    }

    // Reload the current selection against the restored document: a merge can change the
    // values of the selected preset, or remove it entirely.
    //
    // RULE 3 applies here as it does in `syncFromSettings`: a restore merges the seeds by
    // id and keeps every other preset, so it says nothing about the preset the user is
    // editing, and reloading over a dirty draft would discard that edit with no prompt.
    // The one condition that still replaces a dirty draft is the selected preset no longer
    // being in the restored document, because there is then nothing left to save it to.
    const selectedSurvives =
      this.selectedPresetId !== null &&
      restored.presets.some((preset) => preset.id === this.selectedPresetId);
    if (!this.dirty || !selectedSurvives) {
      this.loadDraftFrom(restored, this.selectedPresetId);
    }
    this.notify();
    return true;
  }

  /**
   * Called by the React effect when the settings store's document changes.
   *
   * RULE 3: this returns EARLY, changing nothing, while `dirty` is true or a write is in
   * flight. This mirrors `LanguageMenuController.handleLanguageChanged`'s `pendingCount > 0`
   * guard: a save landing mid-edit must never overwrite the user's unsaved typing.
   */
  syncFromSettings(settings: Settings | null): void {
    if (this.dirty || this.pendingCount > 0) {
      return;
    }
    this.loadDraftFrom(settings, this.selectedPresetId);
    this.notify();
  }

  /**
   * Activates the controller, re-enabling `onChange` callbacks and flushing any change that
   * happened while deactivated.
   */
  activate(): void {
    this.active = true;
    if (this.needsNotify) {
      this.needsNotify = false;
      this.onChange?.(this.getView());
    }
  }

  /**
   * Deactivates the controller, suppressing `onChange` callbacks (e.g. on component unmount).
   * Internal state still mutates normally; it reconciles on the next `activate()`.
   */
  deactivate(): void {
    this.active = false;
  }

  /**
   * Disposes the controller. Currently equivalent to `deactivate()`.
   */
  dispose(): void {
    this.deactivate();
  }

  /**
   * Appends `preset` to `settings`, writes the result, and selects `preset` on success. The
   * shared tail of `addPreset` and `duplicatePreset`.
   *
   * Resolves the id of `preset` when it is now selected, and null when the write failed.
   *
   * RULE 3: it resolves null and keeps the selection when the draft became dirty while the
   * write was in flight. The fields of the current preset stay editable during the write, and
   * a selection now would discard that edit with no prompt. The new preset is in the library
   * all the same, and the user can select it from the list.
   */
  private async writeNewPreset(
    settings: Settings,
    preset: Preset,
  ): Promise<string | null> {
    const next = addPresetToDocument(settings, preset);

    this.pendingCount++;
    this.notify();
    let saved: Settings | null;
    try {
      saved = await this.saveSettingsFn(next);
    } finally {
      this.pendingCount--;
    }

    if (saved === null || this.dirty) {
      this.notify();
      return null;
    }

    this.select(preset.id);
    return preset.id;
  }

  /**
   * Loads a fresh COPY of the preset matching `id` from `settings` as the draft, with `dirty`
   * false, and recomputes `issues` for it. Mutating the returned draft, including its nested
   * `quality`, `resolution`, and `frameRate` fields, never alters the stored preset because
   * `clonePreset` always produces new objects for all of them.
   */
  private loadDraftFrom(settings: Settings | null, id: string | null): void {
    const preset =
      id === null
        ? undefined
        : settings?.presets.find((candidate) => candidate.id === id);
    this.draft = preset ? clonePreset(preset) : null;
    this.issues = preset ? validatePresetFields(preset) : [];
    this.dirty = false;
    this.optionsText = preset ? renderOptionsText(preset) : "";
    this.optionsTextPending = false;
    this.optionsErrors = [];
    this.optionsNotes = [];
    // The gain input shows the loaded gain again.
    this.audioGainText = null;
    // A newly loaded draft never inherits an in-progress "choose a custom encoder" edit from
    // whatever was loaded before it. The same holds for the custom resolution and frame rate:
    // the loaded values then select their choice, if one matches.
    this.videoEncoderIsCustom = false;
    this.audioEncoderIsCustom = false;
    this.resolutionIsCustom = false;
    this.frameRateIsCustom = false;
    this.pixelFormatIsCustom = false;
  }

  /**
   * Emits the current view through `onChange` when active; otherwise records that a
   * reconciling notification is owed on the next `activate()`.
   */
  private notify(): void {
    if (this.active) {
      this.onChange?.(this.getView());
      return;
    }
    this.needsNotify = true;
  }
}

/**
 * Factory helper to create a `PresetLibraryController` instance.
 */
export function createPresetLibraryController(
  options: PresetLibraryControllerOptions = {},
): PresetLibraryController {
  return new PresetLibraryController(options);
}
