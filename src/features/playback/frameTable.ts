/**
 * The real video frames of a source that plays through a MediaSource (ADR 046), and the frame
 * step that moves by them (ADR 022).
 *
 * The MediaSource controller reads the presentation time of each video sample that it appends,
 * so it knows where each frame of the buffered data starts. A live recording can change its frame
 * rate, and its timestamps can drift from the nominal grid. A step that aims at the middle of the
 * next nominal frame can then land in the frame on screen, and the next press of the same step
 * aims at the same place. A step by real frames reaches the next frame wherever it starts.
 */

/** What the playback store reads of the frames of the attached element. */
export interface FrameTable {
  /**
   * The media times at which the video frames of the buffered data start, ascending and with no
   * duplicates. The answer is valid until the next append or remove of the element.
   */
  readonly frameStarts: () => readonly number[];
  /**
   * The media time at which the last frame starts, once the element got the data up to the end of the
   * file. It is absent or null while the table does not know this.
   */
  readonly lastFrameStart?: () => number | null;
}

/**
 * True when `mediaTime`, the time of a frame callback, is the start of the last frame of the file, to within
 * `tolerance` seconds.
 */
export function isLastFrame(
  table: FrameTable | null,
  mediaTime: number,
  tolerance: number,
): boolean {
  const start = table?.lastFrameStart?.() ?? null;
  return start !== null && Math.abs(mediaTime - start) <= tolerance;
}

/** A step of real frames. */
export interface RealFrameStep {
  /** The media time at which the frame that the step reaches starts. */
  readonly start: number;
  /** The media time that the step seeks to, inside that frame. */
  readonly target: number;
}

/**
 * The distance at which a time still names the frame that starts there. A frame callback reports
 * the start of its frame to within a microsecond (ADR 046, measurement 18), and two frames of a
 * video start far more than this apart: a millisecond even at 1000 frames per second.
 */
const FRAME_MATCH_SECONDS = 1e-4;

/** The number of frame starts at or before `time`. */
function countAtOrBefore(starts: readonly number[], time: number): number {
  let low = 0;
  let high = starts.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (starts[middle] <= time) {
      low = middle + 1;
    } else {
      high = middle;
    }
  }
  return low;
}

/**
 * The distance at which a target still names a frame that starts after it. A target on a frame
 * start and that start come from the same timestamp through two conversions, which round
 * differently, as 64.16 against 64.16000000000008. A target one tick before a frame start, such as
 * the last frame before an exclusive Out, must stay in the frame before. A seek aims up to 0.4 ticks
 * behind its tick (ADR 022), so 0.6 ticks are left: 7 µs on the 90 kHz clock of MPEG-TS, and 0.8 µs
 * on a clock of 1/720000.
 */
const TARGET_ROUNDING_SECONDS = 1e-7;

/**
 * True when a move from `from` to `to` stays in the frame that holds `from`, by the frame starts
 * that `starts` knows (ADR 046, measurement 30).
 *
 * The frame that holds `from` is the latest frame that starts at or before it, or up to
 * `TARGET_ROUNDING_SECONDS` after it. The move leaves that frame when a later frame starts at or
 * before `to`, or, for a move back, when that frame starts after `to`. A frame start within
 * `FRAME_MATCH_SECONDS` of `to` counts as passed, so the rounding of `to` does not decide.
 *
 * Where `starts` knows no frame start, a move stays in its frame. With `bounded`, the move must
 * also lie between two frame starts that `starts` knows: the start of the frame that holds
 * `from`, and a start after `to`. A frame too short for the nominal rule of a repair needs that
 * proof.
 */
export function staysInFrame(
  starts: readonly number[],
  from: number,
  to: number,
  bounded = false,
): boolean {
  if (!Number.isFinite(from) || !Number.isFinite(to)) {
    return false;
  }
  const held = countAtOrBefore(starts, from + TARGET_ROUNDING_SECONDS);
  if (bounded) {
    const last = countAtOrBefore(starts, Math.max(from, to) + FRAME_MATCH_SECONDS);
    if (held === 0 || last >= starts.length) {
      return false;
    }
  }
  if (to >= from) {
    return countAtOrBefore(starts, to + FRAME_MATCH_SECONDS) === held;
  }
  return countAtOrBefore(starts, to - FRAME_MATCH_SECONDS) === held;
}

/**
 * The step of `delta` real frames from the frame that holds `from`, or null when `starts` does
 * not know one of the two frames. The step then keeps the nominal step.
 *
 * - The frame that holds `from` is the latest frame that starts at or before it. The last frame
 *   of `starts` holds `from` only up to twice `maxOffset` after its start, or up to the interval
 *   in front of that frame when it is longer, because the data after it can be missing.
 * - The target lies `maxOffset` after the start of the frame that the step reaches, or halfway to
 *   the next frame when that comes sooner. The middle of a frame is safe from the rounding of a
 *   time, and the bound keeps a target in front of a hole in the buffered data out of that hole.
 *   For the last known frame, half the interval in front of it stands in for the next frame, so
 *   a source whose frames come faster than the nominal rate keeps the target in that frame.
 *
 * @param starts The frame starts of a `FrameTable`.
 * @param from The media time that the step counts from: the frame on screen, or the target of a
 *   pending step.
 * @param delta The number of frames, negative for a step back.
 * @param maxOffset The farthest distance of the target from the start of its frame: half the
 *   nominal frame interval.
 */
export function realFrameStep(
  starts: readonly number[],
  from: number,
  delta: number,
  maxOffset: number,
): RealFrameStep | null {
  if (
    !Number.isFinite(from) ||
    !Number.isSafeInteger(delta) ||
    delta === 0 ||
    !(maxOffset > 0)
  ) {
    return null;
  }
  const holder = countAtOrBefore(starts, from + FRAME_MATCH_SECONDS) - 1;
  if (holder < 0) {
    return null;
  }
  if (holder === starts.length - 1) {
    const before = holder > 0 ? starts[holder] - starts[holder - 1] : 0;
    if (from - starts[holder] > Math.max(2 * maxOffset, before)) {
      return null;
    }
  }
  const index = holder + delta;
  if (index < 0 || index >= starts.length) {
    return null;
  }
  const start = starts[index];
  const interval =
    index + 1 < starts.length
      ? starts[index + 1] - start
      : index > 0
        ? start - starts[index - 1]
        : Number.POSITIVE_INFINITY;
  return { start, target: start + Math.min(interval / 2, maxOffset) };
}

/**
 * The frame starts of `starts` and `added` together, ascending, with each start that lies
 * within `FRAME_MATCH_SECONDS` of an earlier one left out.
 */
export function mergeFrameStarts(
  starts: readonly number[],
  added: readonly number[],
): number[] {
  const all = [...starts, ...added].filter((time) => Number.isFinite(time));
  all.sort((a, b) => a - b);
  const merged: number[] = [];
  for (const time of all) {
    const last = merged[merged.length - 1];
    if (last === undefined || time - last > FRAME_MATCH_SECONDS) {
      merged.push(time);
    }
  }
  return merged;
}
