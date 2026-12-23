/**
 * The checked reader of a list of cues that comes from Rust or from the other window (ADR 094).
 *
 * Each part of the page needs the cues of a result in the order of their starts, with no overlap: the
 * preview and the edited video search them that way. Rust reads a file into such a list, and
 * `save_subtitles` refuses another one. So the reader refuses it too.
 *
 * The page of the subtitle window uses the reader, and that page must not reach the types of the
 * editor. So the module does not use the reader of a cue in `recognition/protocol.ts`, which does.
 */

import type { SubtitleCueWire } from "./types";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** True for a whole number that the page reads exactly. */
function isWhole(value: unknown): value is number {
  return Number.isSafeInteger(value);
}

/** A cue that starts at or after `earliestMs`, or null: whole milliseconds, start before end, text. */
function parseCue(value: unknown, earliestMs: number): SubtitleCueWire | null {
  if (!isRecord(value)) {
    return null;
  }
  const { startMs, endMs, text } = value;
  if (
    !isWhole(startMs) ||
    !isWhole(endMs) ||
    startMs < earliestMs ||
    startMs >= endMs ||
    typeof text !== "string" ||
    text.length === 0
  ) {
    return null;
  }
  return { startMs, endMs, text };
}

/**
 * The cues of `value`, or null when it is not a list of at least one cue, when a cue has a time that
 * is not a whole number from 0, an end that is not after its start, or no text, or when a cue starts
 * before the end of the cue before it.
 */
export function parseSubtitleCues(value: unknown): readonly SubtitleCueWire[] | null {
  if (!Array.isArray(value) || value.length === 0) {
    return null;
  }
  const cues: SubtitleCueWire[] = [];
  let previousEndMs = 0;
  for (const item of value as unknown[]) {
    const cue = parseCue(item, previousEndMs);
    if (cue === null) {
      return null;
    }
    cues.push(cue);
    previousEndMs = cue.endMs;
  }
  return cues;
}
