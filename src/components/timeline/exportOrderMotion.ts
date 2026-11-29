/**
 * The motion of the rows of the Export Order dialog (ADR 066), as pure functions.
 *
 * - A **slide** moves a row from the place where the eye last saw it to its new slot. It runs
 *   after the end of a drag, a move with the keys and a sort, so a row never jumps. The dialog
 *   reads the places of the rows before the change, and plays the slides after the commit
 *   (`planExportOrderSlides`). With reduced motion, the dialog plays no slide.
 * - A **renumber** shows that the number of a row changed: the new number rolls in, from below
 *   when it is larger and from above when it is smaller (`renumberedExportOrderRows`). With
 *   reduced motion, the global rule for `animate-in` removes the roll, and the number only fades
 *   in.
 *
 * The module has no React or DOM dependency, so the tests need no document.
 */

/** The duration of a slide, in milliseconds: the value of `--motion-base`, written out. */
export const EXPORT_ORDER_SLIDE_MS = 150;

/** The curve of a slide: the value of `--ease-standard`, written out. */
export const EXPORT_ORDER_SLIDE_EASING = "cubic-bezier(0.2, 0, 0, 1)";

/** A row that moved less than this distance, in CSS pixels, does not slide. */
export const EXPORT_ORDER_SLIDE_MIN_PX = 0.5;

/** One slide: the row of `id` starts `fromPx` from its new slot, positive down, and ends there. */
export interface ExportOrderSlide {
  readonly id: string;
  readonly fromPx: number;
}

/**
 * The slides after a change of the rows. A row slides when it is in both maps and its place
 * changed by at least `EXPORT_ORDER_SLIDE_MIN_PX`.
 *
 * @param before The top of each row where the eye saw it before the change, by id: its slot,
 *   with the offset of a drag or of a slide that still ran.
 * @param after The top of the slot of each row after the change, by id. Both maps use the same
 *   origin.
 */
export function planExportOrderSlides(
  before: ReadonlyMap<string, number>,
  after: ReadonlyMap<string, number>,
): ExportOrderSlide[] {
  const slides: ExportOrderSlide[] = [];
  for (const [id, slotTop] of after) {
    const seenTop = before.get(id);
    if (
      seenTop === undefined ||
      !Number.isFinite(seenTop) ||
      !Number.isFinite(slotTop)
    ) {
      continue;
    }
    const fromPx = seenTop - slotTop;
    if (Math.abs(fromPx) >= EXPORT_ORDER_SLIDE_MIN_PX) {
      slides.push({ id, fromPx });
    }
  }
  return slides;
}

/** How the number of a row changed. */
export type ExportOrderRenumber = "larger" | "smaller";

/**
 * The rows of `next` whose number differs from their number in `previous`, by id. A row that is
 * not in `previous` is new, not renumbered, so it is not in the map.
 */
export function renumberedExportOrderRows(
  previous: readonly string[],
  next: readonly string[],
): ReadonlyMap<string, ExportOrderRenumber> {
  const before = new Map(previous.map((id, index) => [id, index]));
  const renumbered = new Map<string, ExportOrderRenumber>();
  next.forEach((id, index) => {
    const was = before.get(id);
    if (was !== undefined && was !== index) {
      renumbered.set(id, index > was ? "larger" : "smaller");
    }
  });
  return renumbered;
}

/**
 * The classes of a number that changed. The new number rolls in like a counter: a larger number
 * comes up from below, and a smaller number comes down from above.
 */
export const EXPORT_ORDER_RENUMBER_CLASS: Readonly<
  Record<ExportOrderRenumber, string>
> = {
  larger:
    "animate-in fade-in-0 slide-in-from-bottom-1 duration-(--motion-slow) ease-enter",
  smaller:
    "animate-in fade-in-0 slide-in-from-top-1 duration-(--motion-slow) ease-enter",
};
