import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  EXPORT_ORDER_RENUMBER_CLASS,
  EXPORT_ORDER_SLIDE_EASING,
  EXPORT_ORDER_SLIDE_MIN_PX,
  EXPORT_ORDER_SLIDE_MS,
  planExportOrderSlides,
  renumberedExportOrderRows,
} from "./exportOrderMotion";

/** Reads the value of the custom property `name` from its first declaration in `globals.css`. */
function readStylesheetVariable(name: string): string | null {
  const source = readFileSync(
    fileURLToPath(new URL("../../styles/globals.css", import.meta.url)),
    "utf8",
  );
  const match = new RegExp(`${name}:\\s*([^;]+);`).exec(source);
  return match?.[1]?.trim() ?? null;
}

describe("the slides", () => {
  it("use the duration and the curve of the motion tokens", () => {
    // A change of a token on one side only would give the rows another motion than the rest of
    // the application, and no other test would fail.
    expect(readStylesheetVariable("--motion-base")).toBe(`${EXPORT_ORDER_SLIDE_MS}ms`);
    expect(readStylesheetVariable("--ease-standard")).toBe(EXPORT_ORDER_SLIDE_EASING);
  });

  it("move each row from where the eye saw it to its new slot", () => {
    // Row c was dragged from slot 2 and released 10px under slot 0. Rows a and b had moved down
    // one place to open the gap, and b was still on its way.
    const before = new Map([
      ["a", 40],
      ["b", 60],
      ["c", 14],
      ["d", 112],
    ]);
    const after = new Map([
      ["c", 4],
      ["a", 40],
      ["b", 76],
      ["d", 112],
    ]);
    expect(planExportOrderSlides(before, after)).toEqual([
      { id: "c", fromPx: 10 },
      { id: "b", fromPx: -16 },
    ]);
  });

  it("move no row that did not move, or that is new", () => {
    const before = new Map([
      ["a", 4],
      ["b", 40 + EXPORT_ORDER_SLIDE_MIN_PX / 2],
    ]);
    const after = new Map([
      ["a", 4],
      ["b", 40],
      ["c", 76],
    ]);
    expect(planExportOrderSlides(before, after)).toEqual([]);
    expect(
      planExportOrderSlides(new Map([["a", Number.NaN]]), new Map([["a", 4]])),
    ).toEqual([]);
  });
});

describe("the renumber", () => {
  it("names each row whose number changed, and how", () => {
    // Row d moved from the fourth place to the first.
    const renumbered = renumberedExportOrderRows(
      ["a", "b", "c", "d"],
      ["d", "a", "b", "c"],
    );
    expect([...renumbered]).toEqual([
      ["d", "smaller"],
      ["a", "larger"],
      ["b", "larger"],
      ["c", "larger"],
    ]);
  });

  it("names no row of an unchanged order, and no new row", () => {
    expect(renumberedExportOrderRows(["a", "b"], ["a", "b"]).size).toBe(0);
    // After a reset, row x is new and row b keeps its place.
    expect([...renumberedExportOrderRows(["a", "b"], ["x", "b", "a"])]).toEqual([
      ["a", "larger"],
    ]);
  });

  it("rolls a larger number up from below, and a smaller number down from above", () => {
    expect(EXPORT_ORDER_RENUMBER_CLASS.larger).toContain("slide-in-from-bottom");
    expect(EXPORT_ORDER_RENUMBER_CLASS.smaller).toContain("slide-in-from-top");
    // The global rule for reduced motion matches `animate-in`, and keeps only the fade.
    for (const classes of Object.values(EXPORT_ORDER_RENUMBER_CLASS)) {
      expect(classes).toContain("animate-in");
      expect(classes).toContain("fade-in-0");
    }
  });
});
