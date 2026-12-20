/**
 * The merge of a preset draft onto a stored preset that another window or another copy of
 * QuipClip saved (ADR 088).
 *
 * Pure module with no store, no React, and no i18next. The preset editor
 * (`presetLibraryController.ts`) calls it for the merge of a draft onto a new stored preset,
 * compares presets with `presetsEqual`, and compares option lists with `presetValuesEqual`.
 */

import type { Preset } from "./types";

/** A field of a preset that a merge unit holds. `id` is not a merge unit. */
type MergeField = Exclude<keyof Preset, "id">;

/**
 * The merge units of a preset, each with the top-level fields that it holds. A unit is compared
 * and copied as a whole.
 *
 * Each top-level field except `id` is a unit of its own, with one exception: `audioEncoder` and
 * `audioBitrate` are one unit, because one action of the editor changes both. A lossless
 * encoder removes the bitrate, and a change from a lossless encoder to a lossy one sets a
 * bitrate (`withAudioEncoder`, ADR 023).
 *
 * `videoOptions` and `audioOptions` are two units. The extra parameters field writes both lists
 * in one action, but the import of a text keeps each list that the text did not change, and no
 * rule ties one list to the other. `validatePresetFields` checks the byte limit of both lists
 * together after a merge.
 */
const MERGE_UNITS = {
  name: ["name"],
  container: ["container"],
  defaultStreams: ["defaultStreams"],
  videoEncoder: ["videoEncoder"],
  audioEncoder: ["audioEncoder", "audioBitrate"],
  audioSampleRate: ["audioSampleRate"],
  audioChannels: ["audioChannels"],
  audioGainTenthsDb: ["audioGainTenthsDb"],
  adjustAudioGainByDefault: ["adjustAudioGainByDefault"],
  quality: ["quality"],
  resolution: ["resolution"],
  frameRate: ["frameRate"],
  pixelFormat: ["pixelFormat"],
  videoOptions: ["videoOptions"],
  audioOptions: ["audioOptions"],
} as const satisfies Record<string, readonly MergeField[]>;

/** The name of one merge unit. The `audioEncoder` unit also holds `audioBitrate`. */
export type PresetMergeUnit = keyof typeof MERGE_UNITS;

/**
 * Compiles only when every field of `Preset` except `id` is in a merge unit. A new field of
 * `Preset` therefore needs a unit before the build passes.
 */
type AssertNoMissingField<T extends never> = T;
export type PresetMergeFieldCheck = AssertNoMissingField<
  Exclude<MergeField, (typeof MERGE_UNITS)[PresetMergeUnit][number]>
>;

/** The merge units, in the order of the fields of `Preset`. */
export const PRESET_MERGE_UNITS = Object.keys(MERGE_UNITS) as PresetMergeUnit[];

/** The top-level fields that the merge unit `unit` holds. */
export function presetMergeUnitFields(unit: PresetMergeUnit): readonly MergeField[] {
  return MERGE_UNITS[unit];
}

/**
 * Compares two values of a preset by value, nested values included.
 *
 * The values are JSON values, except that the editor can store `NaN` for a number field that
 * does not parse. Two `NaN` values are equal, so a merge compares a field that the user cleared
 * as the same value it has. A key whose value is `undefined` counts as absent: a preset has no
 * key with an `undefined` value, and an absent `audioBitrate` differs from a present one. The
 * order of the keys of an object does not count. The order of the entries of a list counts,
 * because Rust writes the options in that order.
 */
export function presetValuesEqual(a: unknown, b: unknown): boolean {
  if (a === b) {
    return true;
  }
  if (typeof a === "number" && typeof b === "number") {
    return Number.isNaN(a) && Number.isNaN(b);
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    return (
      Array.isArray(a) &&
      Array.isArray(b) &&
      a.length === b.length &&
      a.every((item, index) => presetValuesEqual(item, b[index]))
    );
  }
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) {
    return false;
  }
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const leftKeys = Object.keys(left).filter((key) => left[key] !== undefined);
  const rightKeys = Object.keys(right).filter((key) => right[key] !== undefined);
  return (
    leftKeys.length === rightKeys.length &&
    leftKeys.every((key) => presetValuesEqual(left[key], right[key]))
  );
}

/** Copies a JSON value of a preset, so that the copy shares no object with the source. */
function copyValue<T>(value: T): T {
  if (Array.isArray(value)) {
    return value.map((item: unknown) => copyValue(item)) as T;
  }
  if (typeof value === "object" && value !== null) {
    const copy: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
      copy[key] = copyValue(item);
    }
    return copy as T;
  }
  return value;
}

/** True for a frame rate that the editor accepts: two safe integers above 0. */
function isValidFrameRate(
  rate: Preset["frameRate"],
): rate is Exclude<Preset["frameRate"], "source"> {
  return (
    rate !== "source" &&
    Number.isSafeInteger(rate.n) &&
    Number.isSafeInteger(rate.d) &&
    rate.n > 0 &&
    rate.d > 0
  );
}

/** The greatest common divisor of two safe integers above 0. */
function greatestCommonDivisor(a: number, b: number): number {
  let left = a;
  let right = b;
  while (right !== 0) {
    [left, right] = [right, left % right];
  }
  return left;
}

/**
 * True when `a` and `b` are the same frame rate as Rust stores it.
 *
 * Rust reduces a frame rate when it reads a document (`Rational::new` in `time.rs`), so the
 * document that a save of 60/2 returns holds 30/1. Two valid rates therefore compare by their
 * reduced fractions. A rate that the editor refuses, such as 0/0 or 30/0, compares by its
 * fields, as every other value does: Rust stores no such rate.
 */
function frameRatesEqual(a: Preset["frameRate"], b: Preset["frameRate"]): boolean {
  if (!isValidFrameRate(a) || !isValidFrameRate(b)) {
    return presetValuesEqual(a, b);
  }
  const left = greatestCommonDivisor(a.n, a.d);
  const right = greatestCommonDivisor(b.n, b.d);
  return a.n / left === b.n / right && a.d / left === b.d / right;
}

/**
 * True when `a` and `b` hold the same value in the field `field`, as Rust stores it. The frame
 * rate is the one field that Rust normalizes when it saves a preset. Each other field is stored
 * as it is sent, so it compares with `presetValuesEqual`.
 */
function fieldEqual(a: Preset, b: Preset, field: MergeField): boolean {
  return field === "frameRate"
    ? frameRatesEqual(a.frameRate, b.frameRate)
    : presetValuesEqual(a[field], b[field]);
}

/** True when `a` and `b` hold the same value in each field of the merge unit `unit`. */
function unitEqual(a: Preset, b: Preset, unit: PresetMergeUnit): boolean {
  return MERGE_UNITS[unit].every((field) => fieldEqual(a, b, field));
}

/**
 * True when `a` and `b` are the same preset as Rust stores it: the same id, and the same value
 * in each merge unit. A frame rate compares by its reduced fraction (`frameRatesEqual`), so a
 * draft of 60/2 equals the stored 30/1 that its save returned.
 */
export function presetsEqual(a: Preset, b: Preset): boolean {
  return a.id === b.id && PRESET_MERGE_UNITS.every((unit) => unitEqual(a, b, unit));
}

/**
 * Returns a copy of `target` in which each unit of `units` holds the value of `source`.
 *
 * The copy shares no object with `target` or `source`. A field that `source` does not hold is
 * absent from the copy, never present with an `undefined` value: a unit of `audioEncoder`
 * whose source has no bitrate gives a copy with no `audioBitrate` key (ADR 023).
 */
function withPresetUnits(
  target: Preset,
  source: Preset,
  units: readonly PresetMergeUnit[],
): Preset {
  const next = copyValue(target);
  const record = next as Record<MergeField, unknown>;
  for (const unit of units) {
    for (const field of MERGE_UNITS[unit]) {
      const value = source[field];
      if (value === undefined) {
        delete record[field];
      } else {
        record[field] = copyValue(value);
      }
    }
  }
  return next;
}

/** The outcome of `mergePresetDraft`. */
export type PresetMergeResult = {
  /** The merged draft. It shares no object with the draft, the base, or the stored preset. */
  preset: Preset;
  /**
   * The units that took the value of the stored preset: each unit whose draft value equals its
   * base value. The editor resets its own choices for these units, as a load of the draft
   * resets them.
   */
  storedUnits: PresetMergeUnit[];
};

/**
 * Merges `draft` onto `stored`, by merge unit (ADR 088).
 *
 * `base` is the stored preset that the draft started from. A unit whose draft value equals its
 * base value, as Rust stores it (`presetsEqual`), takes the value of `stored`. Every other unit keeps the draft value, also when
 * `stored` changed that unit too: the user is about to save the draft and sees the value.
 *
 * The merged draft keeps the `id` of `draft`. The caller passes the stored preset with that id.
 */
export function mergePresetDraft(
  draft: Preset,
  base: Preset,
  stored: Preset,
): PresetMergeResult {
  const storedUnits = PRESET_MERGE_UNITS.filter((unit) => unitEqual(draft, base, unit));
  return { preset: withPresetUnits(draft, stored, storedUnits), storedUnits };
}
