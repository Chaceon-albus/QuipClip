import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

/**
 * The styled scroll bar of the timeline (ADR 086).
 *
 * On macOS, only the scroll container of the timeline takes the `::-webkit-scrollbar` rules of
 * `globals.css`. The rules find it by `data-timeline-scroller`, which TimelinePanel writes in
 * its markup. These tests read the sources as text. They check that one rule outside the
 * comments holds every `::-webkit-scrollbar` rule of the stylesheet, the whole selector of that
 * rule and the height of its lane. They check that the scroll container of TimelinePanel
 * writes the attribute, that TimelinePanel writes it on one element only, and that no other
 * `.ts` or `.tsx` file under `src` names it. They do not check the cascade, or how a web view
 * draws the scroll bar.
 */

/**
 * The selectors in the `:is()` list of the rule. The Windows branch, which Linux also takes,
 * styles every element. `:where()` keeps the specificity of the rule at that of the Windows
 * selectors.
 */
const SCROLLBAR_SELECTORS = [
  ':root[data-platform="windows"]',
  ':root[data-platform="windows"] *',
  ':root[data-platform="macos"] :where([data-timeline-scroller])',
];

function readSource(relativePath: string): string {
  return readFileSync(fileURLToPath(new URL(relativePath, import.meta.url)), "utf8");
}

/** Reads `globals.css` with its comments removed, so a rule in a comment does not count. */
function readStylesheet(): string {
  return readSource("../../styles/globals.css").replace(/\/\*[\s\S]*?\*\//g, "");
}

/** Returns the index of the brace that closes the block that the brace at `open` opens. */
function closingBrace(source: string, open: number): number {
  let depth = 0;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === "{") {
      depth += 1;
    } else if (source[index] === "}") {
      depth -= 1;
      if (depth === 0) {
        return index;
      }
    }
  }
  throw new Error(`the block at ${String(open)} has no closing brace`);
}

/** Returns the index of the brace that opens the innermost block around `index`. */
function enclosingOpenBrace(source: string, index: number): number {
  let depth = 0;
  for (let position = index - 1; position >= 0; position -= 1) {
    if (source[position] === "}") {
      depth += 1;
    } else if (source[position] === "{") {
      if (depth === 0) {
        return position;
      }
      depth -= 1;
    }
  }
  throw new Error(`no block holds the index ${String(index)}`);
}

/** Collapses the white space of a selector, so a change of the line breaks does not count. */
function normalizeSelector(selector: string): string {
  return selector
    .replace(/\s+/g, " ")
    .replace(/\(\s/g, "(")
    .replace(/\s\)/g, ")")
    .trim();
}

interface ScrollbarRule {
  /** The whole selector of the rule, with its white space collapsed. */
  readonly selector: string;
  /** The index of the brace that opens the block of the rule. */
  readonly open: number;
  /** The index of the brace that closes the block of the rule. */
  readonly close: number;
  /** The text between the two braces. */
  readonly body: string;
}

/**
 * Finds the rule that holds the first `&::-webkit-scrollbar` rule of the stylesheet. Its
 * selector is all the text from the end of the rule, the block or the declaration before it,
 * up to the brace that opens its block.
 */
function findScrollbarRule(stylesheet: string): ScrollbarRule {
  const lane = /&::-webkit-scrollbar\s*\{/.exec(stylesheet);
  if (lane === null) {
    throw new Error("globals.css has no &::-webkit-scrollbar rule");
  }
  const open = enclosingOpenBrace(stylesheet, lane.index);
  const start =
    Math.max(
      stylesheet.lastIndexOf("{", open - 1),
      stylesheet.lastIndexOf("}", open - 1),
      stylesheet.lastIndexOf(";", open - 1),
    ) + 1;
  const close = closingBrace(stylesheet, open);
  return {
    selector: normalizeSelector(stylesheet.slice(start, open)),
    open,
    close,
    body: stylesheet.slice(open + 1, close),
  };
}

describe("the scroll bar of the timeline", () => {
  it("has one rule that holds every scroll bar rule of the stylesheet", () => {
    const stylesheet = readStylesheet();
    const rule = findScrollbarRule(stylesheet);
    const outside = Array.from(
      stylesheet.matchAll(/::-webkit-scrollbar/g),
      (match) => match.index,
    ).filter((index) => index < rule.open || index > rule.close);
    expect(outside).toEqual([]);
  });

  it("is styled on macOS, where every other scroll bar stays the system one", () => {
    // The whole selector, so no selector before or after the `:is()` widens the rule.
    expect(findScrollbarRule(readStylesheet()).selector).toBe(
      `:is(${SCROLLBAR_SELECTORS.join(", ")})`,
    );
  });

  it("has a lane of 8px", () => {
    const lane = /&::-webkit-scrollbar\s*\{([^{}]*)\}/.exec(
      findScrollbarRule(readStylesheet()).body,
    );
    expect(lane).not.toBeNull();
    const declarations = (lane?.[1] ?? "")
      .split(";")
      .map((declaration) => declaration.trim().replace(/\s*:\s*/, ": "));
    expect(declarations).toContain("height: 8px");
  });

  it("marks the scroll container of the panel", () => {
    expect(readSource("./TimelinePanel.tsx")).toMatch(
      /<div\s+ref=\{scrollRef\}\s+data-timeline-scroller=""/,
    );
  });

  it("marks no other element", () => {
    const sourceRoot = fileURLToPath(new URL("../../", import.meta.url));
    const thisFile = fileURLToPath(import.meta.url);
    // The whole name, with or without a value. React renders the attribute with no value as
    // "true", and the rule matches it too.
    const naming = readdirSync(sourceRoot, { encoding: "utf8", recursive: true })
      .filter((path) => /\.tsx?$/.test(path) && join(sourceRoot, path) !== thisFile)
      .filter((path) =>
        /\bdata-timeline-scroller\b/.test(readFileSync(join(sourceRoot, path), "utf8")),
      );
    expect(naming).toEqual([join("components", "timeline", "TimelinePanel.tsx")]);

    // A JSX attribute follows white space. A mention in a comment stands between backticks.
    const attributes = readSource("./TimelinePanel.tsx").match(
      /\sdata-timeline-scroller(?=[\s=/>])/g,
    );
    expect(attributes).toHaveLength(1);
  });
});
