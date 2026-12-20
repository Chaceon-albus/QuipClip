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
 * draft, with the base that the draft started from. Everything else it reads from the
 * settings document and writes through the store's `saveSettings` action.
 *
 * A document that another window or another copy of QuipClip saved can reach a dirty draft.
 * The controller then merges the draft onto the preset of that document, by field, and keeps
 * the fields that the user changed (ADR 088, `presetMerge.ts`).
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
  mergePresetDraft,
  presetsEqual,
  presetValuesEqual,
} from "@/features/settings/presetMerge";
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
import { settingsStore, type SettingsStore } from "@/features/settings/store";
import type { ExportStreams } from "@/features/export/types";
import type {
  Preset,
  PresetAudioChannels,
  PresetOption,
  PresetAudioSampleRate,
  PresetContainer,
  QualityKind,
  Settings,
  SettingsStatus,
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

/** Copies an option list and each of its entries. */
function copyOptions(options: readonly PresetOption[]): PresetOption[] {
  return options.map((option) => ({ ...option }));
}

/**
 * True when `settings` does not hold the preset of `draft` and has no room to add it, because
 * `canAddPreset` is false for its preset count (ADR 090). See
 * `PresetLibraryView.saveNeedsRoom`. False when there is no document or no draft.
 */
function lacksRoomForDraft(settings: Settings | null, draft: Preset | null): boolean {
  if (settings === null || draft === null) {
    return false;
  }
  return (
    !settings.presets.some((preset) => preset.id === draft.id) &&
    !canAddPreset(settings.presets.length)
  );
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

  /**
   * True when the document does not hold the preset of the draft and the library already holds
   * `MAX_PRESETS` presets (ADR 090). A save would add the preset again (ADR 088), and Rust would
   * refuse the document, so `canSave` is false. The line beside Save says why. The value
   * follows each document that reaches the controller: a delete of another preset, or the
   * return of the preset, makes it false again.
   */
  saveNeedsRoom: boolean;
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
   * draft loads again (a select, a cancel, or a document whose preset is not equal to the clean
   * draft), a merge gives the gain the stored value (ADR 088), or the selected preset is
   * deleted.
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
   * Reads the status of the settings store. Defaults to the settings store's current status.
   * The store publishes the document of a save with the status `saving` before the write ends,
   * and rolls it back when the write fails, so the controller merges no document while the
   * status is `saving` (ADR 088).
   */
  getSettingsStatus?: () => SettingsStatus;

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
}

/**
 * Controller managing the export preset library dialog: selection, the unsaved draft, and the
 * writes that commit a draft to the settings document.
 *
 * STALE-BASE HAZARD: `restoreDefaultPresets` publishes its restored document only after the
 * IPC call resolves, unlike `saveSettings`, which the store applies optimistically. A write
 * action (`saveDraft`, `addPreset`, `duplicatePreset`, `deletePreset`, `setActive`) called
 * WHILE a restore is in flight computes its next document from the pre-restore library. The
 * store, not this controller, protects the restored document: a Restore that succeeds raises
 * the re-base floor of the store, so that write goes out with its old revision, and Rust
 * refuses it with `settingsConflict` (ADR 090). The view MUST still disable every write action
 * while `view.pending` is true; `pending` is exposed on the view for exactly this purpose.
 * Without that gate, the write is refused and the user sees the conflict error for an edit made
 * in this window. The gate avoids that refusal.
 */
export class PresetLibraryController {
  private readonly getSettingsFn: () => Settings | null;
  private readonly getSettingsStatusFn: () => SettingsStatus;
  private readonly saveSettingsFn: (settings: Settings) => Promise<Settings | null>;
  private readonly restoreDefaultPresetsFn: () => Promise<Settings | null>;
  private readonly generateIdFn: () => string;

  // The listeners of `subscribe`, and the view that `getSnapshot` returns: the view that the
  // last notification built. Null until the first `getSnapshot` or notification.
  private readonly listeners = new Set<() => void>();
  private snapshot: PresetLibraryView | null = null;

  private pendingCount = 0;

  private selectedPresetId: string | null = null;
  private draft: Preset | null = null;
  private dirty = false;
  private issues: PresetFieldIssue[] = [];

  // The base of the draft (ADR 088): a copy of the stored preset that the draft started from.
  // A load sets it, a save of the draft that succeeds sets it to the preset that the save
  // wrote, and a merge sets it to the stored preset that the merge took. Null while there is
  // no draft. A document that does not hold the preset of the draft keeps it.
  private base: Preset | null = null;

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

  // The text base (ADR 088): a copy of the two option lists of the draft, taken when the text
  // of the extra parameters field becomes pending, that is, at the first change of the field
  // after a load, an import, or a merge that rendered the field. The text holds both lists
  // whole, so a list of the text that equals its list here is a list that the text did not
  // change. Null while no text is pending.
  private optionsTextBase: Pick<Preset, "videoOptions" | "audioOptions"> | null = null;

  // The typed text of the audio gain input, or null until the user edits it: see
  // `PresetLibraryView.audioGainText`.
  private audioGainText: string | null = null;

  constructor(options: PresetLibraryControllerOptions = {}) {
    this.getSettingsFn =
      options.getSettings ?? (() => settingsStore.getState().settings);
    this.getSettingsStatusFn =
      options.getSettingsStatus ?? (() => settingsStore.getState().status);
    this.saveSettingsFn =
      options.saveSettings ?? ((next) => settingsStore.getState().saveSettings(next));
    this.restoreDefaultPresetsFn =
      options.restoreDefaultPresets ??
      (() => settingsStore.getState().restoreDefaultPresets());
    this.generateIdFn = options.generateId ?? (() => crypto.randomUUID());
  }

  /**
   * Adds `listener`, which runs after each change of the view, and returns the function that
   * removes it. With `getSnapshot`, this is the external store that `PresetLibrarySection` reads
   * through `useSyncExternalStore`.
   *
   * A change that `useSyncExternalStore` hears is a synchronous update, so React renders it
   * before the next task. A change that the controller makes from an IPC continuation, such as
   * a merge after a save of another copy (ADR 088), is therefore on screen before the next input
   * event of the user. An input handler then never reads a field that the screen still showed
   * with its value from before the change.
   *
   * An arrow function, so that the view can pass it without its object.
   */
  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /**
   * Returns the view to render: the view that the last notification built. It returns the same
   * object until the next notification, as `useSyncExternalStore` requires. Before the first
   * notification, the first call builds it.
   *
   * It does not read the store again, so it holds the library of the last notification. A
   * write of this controller notifies before it calls the store, and the store publishes the
   * document of a save at once, before the write reaches the disk. Until the next notification,
   * the screen therefore keeps the library from before the write: the row of a preset that a
   * delete removes stays, and a test result does not move to the preset of a save that can still
   * fail. The next notification shows the library that the store then holds. That is usually
   * the notification when the write settles. An edit of the draft while the write is in flight
   * also notifies, and the screen then shows the document that the store published for the
   * write, as it did before this snapshot existed.
   *
   * An arrow function, so that the view can pass it without its object.
   */
  readonly getSnapshot = (): PresetLibraryView => {
    this.snapshot ??= this.getView();
    return this.snapshot;
  };

  /**
   * Builds the current view from the state of the controller and the current document of the
   * store. Each call builds a new object. An event handler reads the view here, so it gets the
   * library that the store holds now, also during a write. The screen renders `getSnapshot`.
   */
  getView(): PresetLibraryView {
    const settings = this.getSettingsFn();
    const presets = settings?.presets ?? [];
    const saveNeedsRoom = lacksRoomForDraft(settings, this.draft);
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
        this.dirty &&
        this.issues.length === 0 &&
        this.optionsErrors.length === 0 &&
        !saveNeedsRoom,
      saveNeedsRoom,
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
   * The first change of the field after a load, an import, or a merge that rendered the field
   * keeps a copy of the two option lists of the draft as the text base (ADR 088). A later change
   * keeps that copy.
   *
   * No-op when there is no draft.
   */
  setOptionsText(raw: string): void {
    if (!this.draft) {
      return;
    }
    if (!this.optionsTextPending) {
      this.optionsTextBase = {
        videoOptions: copyOptions(this.draft.videoOptions),
        audioOptions: copyOptions(this.draft.audioOptions),
      };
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
   * imported values, the text becomes the canonical text of the lists of the draft, and the
   * notes of the import show. A flag such as `-crf` therefore leaves the text and shows in its
   * field. On failure, the draft does not change, and the errors show. The checks and the notes
   * of the import read the draft, so a field that the user changed while the text was pending,
   * such as the quality kind, counts.
   *
   * One exception keeps a merge that ran while the text was pending (ADR 088). The text holds
   * both option lists whole. A list of the text that equals that list of the text base is a list
   * that the text did not change, and the draft then keeps the list that it held before the
   * import, such as a list that the merge took from the disk. With no merge in between, the
   * lists of the draft equal the text base, so the import gives the same draft as before.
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
    const imported = { ...result.preset };
    const textBase = this.optionsTextBase;
    if (textBase !== null) {
      if (presetValuesEqual(imported.videoOptions, textBase.videoOptions)) {
        imported.videoOptions = copyOptions(this.draft.videoOptions);
      }
      if (presetValuesEqual(imported.audioOptions, textBase.audioOptions)) {
        imported.audioOptions = copyOptions(this.draft.audioOptions);
      }
    }
    this.draft = imported;
    this.issues = validatePresetFields(this.draft);
    this.dirty = true;
    this.optionsText = renderOptionsText(this.draft);
    this.optionsTextPending = false;
    this.optionsTextBase = null;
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
   * when the import of a pending text fails, when `issues` is non-empty, when the settings
   * document has not loaded yet, or when that document does not hold the preset of the draft
   * and already holds `MAX_PRESETS` presets (`PresetLibraryView.saveNeedsRoom`, ADR 090). The
   * last check reads the document that the store holds at the call, as the choice between an
   * update and an add does, so a document that the view has not shown yet counts. Clears
   * `dirty` only when the write succeeds AND `this.draft` is still the draft this call
   * started with; a `null` result from `saveSettings` (the store's failure signal) does not
   * clear it, so the user's edit is not lost. The rule of ADR 088 then applies to the document
   * that the store holds. When another copy saved the same edit, the merge can leave the draft
   * equal to the stored preset, and the draft then becomes clean, because no unsaved change
   * remains.
   *
   * The identity check guards against a stale completion: the user can `select` a different
   * preset (or keep typing into it) while this write is in flight, and a `dirty` clear that
   * belongs to the OLD draft must never land on that unrelated, still-unsaved draft (RULE 3).
   * `LanguageMenuController` guards its analogous race with a monotonic request id; this
   * controller only ever has one draft at a time, so comparing draft identity is enough --
   * a second request-id counter here would duplicate state the settings store already owns.
   *
   * A write that succeeds sets the base of the draft to the preset of the document that the store
   * returned for it (ADR 088), also when an edit made while the write was in flight keeps the
   * draft dirty. That document, not the draft that the write sent, is the base, because Rust can
   * normalize a value, such as a frame rate of 60/2 to 30/1. A load of the draft while the write
   * was in flight set the base itself, and the write then leaves it. When the write settles, the
   * controller applies the rule of ADR 088 to the newest document of the store
   * (`reconcileAfterWrite`).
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
    if (!settings || lacksRoomForDraft(settings, this.draft)) {
      return false;
    }

    const draft = this.draft;
    const baseAtStart = this.base;
    const exists = settings.presets.some((preset) => preset.id === draft.id);
    const next = exists
      ? updatePreset(settings, draft)
      : addPresetToDocument(settings, draft);

    this.pendingCount++;
    this.notify();
    let saved: Settings | null;
    try {
      saved = await this.saveSettingsFn(next);
    } catch (error) {
      this.endRejectedWrite();
      throw error;
    }
    this.pendingCount--;

    if (saved === null) {
      this.reconcileAfterWrite();
      this.notify();
      return false;
    }

    const written = saved.presets.find((preset) => preset.id === draft.id);
    if (
      this.base === baseAtStart &&
      this.draft?.id === draft.id &&
      written !== undefined
    ) {
      this.base = clonePreset(written);
    }
    // Text typed into the extra parameters field while the write ran is not in the write, and
    // it does not replace `this.draft`, so the identity check alone would miss it.
    if (this.draft === draft && !this.optionsTextPending) {
      this.dirty = false;
    }
    this.reconcileAfterWrite();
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
   * stays on the draft. When `saveDraft` refuses or fails, this method resolves false too, also
   * when the merge after a refused save made the draft clean (ADR 088). The switch or the close
   * then does not run by itself, and the prompt closes because no unsaved change remains.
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
   *
   * Refuses and performs no IPC when the document does not hold `id`. A dirty draft whose
   * preset another copy deleted stays (ADR 088), and a delete would then discard it while it
   * removes nothing.
   */
  async deletePreset(id: string): Promise<boolean> {
    const settings = this.getSettingsFn();
    if (!settings || !settings.presets.some((preset) => preset.id === id)) {
      return false;
    }

    const next = deletePresetFromDocument(settings, id);

    this.pendingCount++;
    this.notify();
    let saved: Settings | null;
    try {
      saved = await this.saveSettingsFn(next);
    } catch (error) {
      this.endRejectedWrite();
      throw error;
    }
    this.pendingCount--;

    if (saved === null) {
      this.reconcileAfterWrite();
      this.notify();
      return false;
    }

    if (this.selectedPresetId === id) {
      this.selectedPresetId = null;
      this.loadDraftFrom(null, null);
    }
    this.reconcileAfterWrite();
    this.notify();
    return true;
  }

  /**
   * Sets the active preset id and writes the resulting document.
   *
   * Refuses and performs no IPC when the document does not hold `id`. `setActivePreset` would
   * write an unchanged document for it, and report a success for a default that did not
   * change. This happens for a dirty draft whose preset another copy deleted (ADR 088): the
   * preset is not stored until a save adds it again.
   */
  async setActive(id: string): Promise<boolean> {
    const settings = this.getSettingsFn();
    if (!settings || !settings.presets.some((preset) => preset.id === id)) {
      return false;
    }

    const next = setActivePreset(settings, id);

    this.pendingCount++;
    this.notify();
    let saved: Settings | null;
    try {
      saved = await this.saveSettingsFn(next);
    } catch (error) {
      this.endRejectedWrite();
      throw error;
    }
    this.pendingCount--;
    this.reconcileAfterWrite();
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
   *
   * When the restore settles, the draft follows the rule of ADR 088, as after every write of
   * this controller (`reconcileAfterWrite`): a clean draft loads from the newest document when
   * the restore changed or removed its preset, a dirty draft merges a preset that the document
   * changed, and a dirty draft whose preset the document does not hold stays as it is.
   */
  async restoreDefaults(): Promise<boolean> {
    this.pendingCount++;
    this.notify();
    let restored: Settings | null;
    try {
      restored = await this.restoreDefaultPresetsFn();
    } catch (error) {
      this.endRejectedWrite();
      throw error;
    }
    this.pendingCount--;

    this.reconcileAfterWrite();
    this.notify();
    return restored !== null;
  }

  /**
   * Called by the React effect when the settings store publishes a document, and when the
   * store leaves the status `saving`. `status` is the status that the store published with
   * `settings`, and it defaults to the current status of the store.
   *
   * This applies the rule of ADR 088 to `settings` (`reconcile`): a clean draft loads from it
   * when its preset differs from the draft, and a dirty draft keeps the unsaved edits of the
   * user and takes the other fields from it.
   *
   * RULE 3: this returns EARLY, changing nothing, while a write of this controller is in flight
   * or the store is `saving`. This mirrors `LanguageMenuController.handleLanguageChanged`'s
   * `pendingCount > 0` guard. The store publishes the document of a save before the write ends,
   * and rolls it back when the write fails, so that document is not yet the file. A write of
   * this controller applies the rule itself when it settles (`reconcileAfterWrite`).
   */
  syncFromSettings(
    settings: Settings | null,
    status: SettingsStatus = this.getSettingsStatusFn(),
  ): void {
    if (status === "saving" || this.pendingCount > 0) {
      return;
    }
    this.reconcile(settings);
    this.notify();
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
    } catch (error) {
      this.endRejectedWrite();
      throw error;
    }
    this.pendingCount--;

    if (saved === null || this.dirty) {
      this.reconcileAfterWrite();
      this.notify();
      return null;
    }

    // The selection loads the new preset, which is the rule of ADR 088 for a clean draft.
    this.select(preset.id);
    return preset.id;
  }

  /**
   * Applies the rule of ADR 088 to the newest document of the store when a write of this
   * controller settles. It runs only when no other write of this controller is in flight and
   * the store is not `saving`. Otherwise the write that settles last, or the confirmed document
   * that the store publishes when it leaves `saving` (`syncFromSettings`), applies the rule.
   *
   * This covers a confirmed document that the store published while the write was in flight,
   * which `syncFromSettings` ignored. An example is a document of the main window that holds a
   * change of another copy, and that the store publishes again when it rolls back a refused
   * save.
   */
  private reconcileAfterWrite(): void {
    if (this.pendingCount > 0 || this.getSettingsStatusFn() === "saving") {
      return;
    }
    this.reconcile(this.getSettingsFn());
  }

  /**
   * Applies the rule of ADR 088 to a confirmed document:
   *
   * - A clean draft loads from the document (`loadDraftFrom`) when the document does not hold
   *   the selected preset, or holds it with a value that is not equal to the draft. A clean
   *   draft that equals the stored preset stays as it is, with the choices of the editor: a
   *   write of this controller then does not close an open custom choice, clear the notes of an
   *   import, or rewrite the typed text of the gain field.
   * - A dirty draft whose preset the document holds is merged when that preset is not equal to
   *   the base (`mergeDraft`). A dirty draft whose preset is equal to the base does not change.
   * - "Equal" means equal as Rust stores the preset (`presetsEqual`): a frame rate compares by
   *   its reduced fraction, so a draft of 60/2 equals the stored 30/1 that its save returned.
   * - A dirty draft whose preset the document does not hold stays as it is, and so does the
   *   base. A save then adds the preset again, and when the preset comes back in a later
   *   document, the merge compares against the base that stayed.
   *
   * It does not notify. The caller notifies once.
   */
  private reconcile(settings: Settings | null): void {
    const draft = this.draft;
    if (!this.dirty || draft === null) {
      const selectedId = this.selectedPresetId;
      const selected =
        selectedId === null
          ? undefined
          : settings?.presets.find((preset) => preset.id === selectedId);
      if (draft !== null && selected !== undefined && presetsEqual(selected, draft)) {
        return;
      }
      this.loadDraftFrom(settings, selectedId);
      return;
    }
    const stored = settings?.presets.find((preset) => preset.id === draft.id);
    const base = this.base;
    if (stored === undefined || base === null || presetsEqual(stored, base)) {
      return;
    }
    this.mergeDraft(draft, base, stored);
  }

  /**
   * Merges the dirty draft onto `stored`, by merge unit (`mergePresetDraft`, ADR 088): each
   * unit that the user did not change takes the stored value, and each unit that the user
   * changed keeps the draft value.
   *
   * - A pending text of the extra parameters field is not imported. The field keeps its text,
   *   its errors, and its text base (the copy of the option lists), and the merge compares the
   *   draft without the text. Without
   *   a pending text, the field shows the text of the merged draft, and its errors and notes
   *   clear, as a load clears them.
   * - A unit that takes the stored value resets the choices of the editor for it, as a load
   *   does: the custom encoders, the custom resolution and frame rate, the custom pixel format,
   *   and the typed text of the gain input.
   * - The base becomes a copy of `stored`, and `issues` follow the merged draft, so a merged
   *   pair that the editor refuses shows its issue.
   * - Nothing is saved. The draft stays dirty while it differs from `stored` or a text is
   *   pending. When it equals `stored` and no text is pending, it becomes clean, also after a
   *   refused save of an edit that the other copy made too. The view then drops a prompt for
   *   unsaved changes, and a switch or a close that the prompt held back does not run by itself.
   */
  private mergeDraft(draft: Preset, base: Preset, stored: Preset): void {
    const merged = mergePresetDraft(draft, base, stored);
    this.draft = merged.preset;
    this.base = clonePreset(stored);
    this.issues = validatePresetFields(this.draft);
    for (const unit of merged.storedUnits) {
      switch (unit) {
        case "videoEncoder":
          this.videoEncoderIsCustom = false;
          break;
        case "audioEncoder":
          this.audioEncoderIsCustom = false;
          break;
        case "resolution":
          this.resolutionIsCustom = false;
          break;
        case "frameRate":
          this.frameRateIsCustom = false;
          break;
        case "pixelFormat":
          this.pixelFormatIsCustom = false;
          break;
        case "audioGainTenthsDb":
          this.audioGainText = null;
          break;
        default:
          break;
      }
    }
    if (!this.optionsTextPending) {
      this.optionsText = renderOptionsText(this.draft);
      this.optionsErrors = [];
      this.optionsNotes = [];
    }
    this.dirty = this.optionsTextPending || !presetsEqual(this.draft, stored);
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
    this.base = preset ? clonePreset(preset) : null;
    this.issues = preset ? validatePresetFields(preset) : [];
    this.dirty = false;
    this.optionsText = preset ? renderOptionsText(preset) : "";
    this.optionsTextPending = false;
    this.optionsTextBase = null;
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
   * Builds the snapshot from the current state and document, then runs each listener of
   * `subscribe`. Every change of the state of the controller ends with a call of this method.
   *
   * The snapshot is built here, not when the view reads it, from the document that the store
   * holds now, also a document that the store published for a write in flight. A document that
   * the store publishes after this call, such as the document of a save that this controller
   * starts next, then does not reach the screen before the next notification.
   *
   * With no listener, such as before the view mounts or after it unmounts, the snapshot still
   * follows the state. `useSyncExternalStore` reads the snapshot again when it subscribes, so a
   * change made while no listener was there still shows.
   */
  private notify(): void {
    this.snapshot = this.getView();
    for (const listener of [...this.listeners]) {
      listener();
    }
  }

  /**
   * Ends a write of this controller whose saver rejected. The saver of the store never rejects,
   * but an injected one can. The write no longer counts as pending, the rule of ADR 088 applies
   * to the newest document, as after a write that failed, and the view hears of it. The caller
   * then lets the rejection through.
   */
  private endRejectedWrite(): void {
    this.pendingCount--;
    this.reconcileAfterWrite();
    this.notify();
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

/**
 * Passes each document of `store` to `controller.syncFromSettings`, with the status that the
 * store published it with. It passes the current document at once, and returns the function
 * that ends the subscription. `PresetLibrarySection` calls it from an effect.
 *
 * It compares the settings slice rather than passing every store write. The store publishes
 * pure lifecycle transitions ("loading", "saving", "ready") that leave `settings` referentially
 * identical. The rule of ADR 088 would leave the draft as it is for each of them, so the filter
 * only saves the redundant syncs and the notifications that they would send.
 *
 * The one transition that counts is the end of `saving`. The controller ignores a document
 * that the store publishes while it is `saving` (ADR 088), so the document that the store holds
 * when it leaves `saving` reaches the controller, also when it is the same object.
 */
export function subscribeControllerToStore(
  controller: Pick<PresetLibraryController, "syncFromSettings">,
  store: Pick<SettingsStore, "getState" | "subscribe">,
): () => void {
  let previous = store.getState().settings;
  let previousStatus = store.getState().status;
  controller.syncFromSettings(previous, previousStatus);
  return store.subscribe((state) => {
    const leftSaving = previousStatus === "saving" && state.status !== "saving";
    previousStatus = state.status;
    if (state.settings === previous && !leftSaving) {
      return;
    }
    previous = state.settings;
    controller.syncFromSettings(state.settings, state.status);
  });
}
