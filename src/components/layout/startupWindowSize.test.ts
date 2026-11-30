import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { DEFAULT_PREVIEW_ASPECT_RATIO } from "@/components/preview/previewAspectRatio";
import { DEFAULT_TIMELINE_HEIGHT_PX } from "@/features/settings/timelineHeightPreference";
import { TITLE_BAR_HEIGHT_PX } from "./titleBarLayout";

/**
 * The size of the main window at start (ADR 081).
 *
 * `src-tauri/src/main_window.rs` computes the size at which a 16:9 picture fills the preview
 * area. It repeats the sizes of the shell for that: the heights of the fixed parts of the
 * column, and the padding and the border around the picture. Most of those sizes are classes
 * in a component and not constants, so these tests read the sources of both sides and compare
 * them. A change to one side only would leave a band beside the picture at start, and no other
 * test would fail.
 */

function readSource(relativePath: string): string {
  return readFileSync(fileURLToPath(new URL(relativePath, import.meta.url)), "utf8");
}

const RUST_SOURCE = readSource("../../../src-tauri/src/main_window.rs");

/** Reads a `const <name>: f64 = <number>;` of `main_window.rs`. */
function rustConstant(name: string): number {
  const match = new RegExp(`const ${name}: f64 = ([0-9]+(?:\\.[0-9]+)?);`).exec(
    RUST_SOURCE,
  );
  if (match === null) {
    throw new Error(`main_window.rs has no constant ${name}`);
  }
  return Number(match[1]);
}

/** One step of the Tailwind spacing scale in CSS pixels: 0.25rem at a root size of 16px. */
const SPACING_STEP_PX = 4;

/**
 * Returns the classes of the one `className` literal that a pattern captures in a source. The
 * pattern has one group for each literal.
 */
function capturedClasses(source: string, pattern: RegExp): string[][] {
  const match = pattern.exec(source);
  if (match === null) {
    throw new Error(`no element matches ${String(pattern)}`);
  }
  return match.slice(1).map((literal) => literal.split(/\s+/));
}

/** Returns the number of a spacing class such as `pt-2`, for the prefix `pt`. */
function spacingSteps(classes: readonly string[], prefix: string): number {
  const pattern = new RegExp(`^${prefix}-([0-9]+(?:\\.[0-9]+)?)$`);
  const steps = classes.flatMap((name) => {
    const match = pattern.exec(name);
    return match === null ? [] : [Number(match[1])];
  });
  if (steps.length !== 1) {
    throw new Error(`expected one ${prefix}-<n> class in "${classes.join(" ")}"`);
  }
  return steps[0];
}

describe("the size of the main window at start", () => {
  it("repeats the height of the title bar", () => {
    expect(rustConstant("TITLE_BAR_HEIGHT")).toBe(TITLE_BAR_HEIGHT_PX);
    // The constant is not the markup. The first class literal of the header holds the height.
    const [header] = capturedClasses(
      readSource("./TitleBar.tsx"),
      /<header\b[^<]*?className=\{cn\([^"]*"([^"]*)"/,
    );
    expect(spacingSteps(header, "h") * SPACING_STEP_PX).toBe(
      rustConstant("TITLE_BAR_HEIGHT"),
    );
  });

  it("repeats the padding of the preview pane", () => {
    const [section] = capturedClasses(
      readSource("../preview/PreviewPane.tsx"),
      /<section[^<]*?data-preview-region=""[^<]*?className="([^"]*)"/,
    );
    expect(spacingSteps(section, "p") * SPACING_STEP_PX).toBe(
      rustConstant("PREVIEW_PADDING"),
    );
  });

  it("repeats the border of the preview frame", () => {
    const match = /--preview-frame-edges:\s*([0-9]+(?:\.[0-9]+)?)px;/.exec(
      readSource("../../styles/globals.css"),
    );
    expect(match).not.toBeNull();
    // The custom property is the border at two sides.
    expect(Number(match?.[1])).toBe(2 * rustConstant("PREVIEW_FRAME_BORDER"));
  });

  it("repeats the height of the timecode row", () => {
    // The row that holds the timecode, and the box in it that fixes the height of the row.
    const [row, box] = capturedClasses(
      readSource("../preview/PreviewPane.tsx"),
      /<div className="([^"]*)">\s*<div className="([^"]*)">\s*\{sequenceMedia \? \(\s*<PreviewTimecode\b/,
    );
    const heightPx =
      (spacingSteps(row, "pt") + spacingSteps(box, "h")) * SPACING_STEP_PX;
    expect(heightPx).toBe(rustConstant("TIMECODE_ROW_HEIGHT"));
  });

  it("repeats the height of the transport bar", () => {
    const [section] = capturedClasses(
      readSource("../transport/TransportBar.tsx"),
      /<section className="([^"]*)"/,
    );
    expect(section).toContain(`h-[${rustConstant("TRANSPORT_BAR_HEIGHT")}px]`);
  });

  it("repeats the default height of the timeline area", () => {
    expect(rustConstant("DEFAULT_TIMELINE_HEIGHT")).toBe(DEFAULT_TIMELINE_HEIGHT_PX);
  });

  it("repeats the height of the status bar", () => {
    const [footer] = capturedClasses(
      readSource("./StatusBar.tsx"),
      /<footer className="([^"]*)"/,
    );
    expect(spacingSteps(footer, "h") * SPACING_STEP_PX).toBe(
      rustConstant("STATUS_BAR_HEIGHT"),
    );
  });

  it("fits the ratio of the frame that shows no picture", () => {
    expect(
      rustConstant("PICTURE_WIDTH_UNITS") / rustConstant("PICTURE_HEIGHT_UNITS"),
    ).toBe(DEFAULT_PREVIEW_ASPECT_RATIO);
  });
});
