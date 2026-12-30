import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProgressBar, type ProgressBarProps } from "./ProgressBar";
import { usePageHidden } from "./usePageHidden";

vi.mock("./usePageHidden", () => ({ usePageHidden: vi.fn(() => false) }));

/** The classes of the track and of the fill of a bar. */
function classesOf(props: ProgressBarProps): { track: string[]; fill: string[] } {
  const markup = renderToStaticMarkup(createElement(ProgressBar, props));
  const [track = "", fill = ""] = [...markup.matchAll(/class="([^"]*)"/g)].map(
    (match) => match[1] ?? "",
  );
  return { track: track.split(" "), fill: fill.split(" ") };
}

const TRACK_TRANSITION = "transition-[background-color,--progress-from,--progress-to]";

describe("the transitions of the progress bar", () => {
  beforeEach(() => {
    vi.mocked(usePageHidden).mockReturnValue(false);
  });

  it("eases the fill and the colours while the page shows", () => {
    const { track, fill } = classesOf({ value: 40 });
    expect(track).toContain(TRACK_TRANSITION);
    expect(track).not.toContain("transition-none");
    expect(fill).toContain("transition-[width]");
    expect(fill).not.toContain("transition-none");
  });

  it("has no transition while the page is hidden, so a value shows at once", () => {
    vi.mocked(usePageHidden).mockReturnValue(true);
    const { track, fill } = classesOf({ value: 40 });
    expect(track).toContain("transition-none");
    expect(track).not.toContain(TRACK_TRANSITION);
    expect(fill).toContain("transition-none");
    expect(fill).not.toContain("transition-[width]");
  });

  it("keeps the transitions off in a hidden page when the caller gives a transition", () => {
    vi.mocked(usePageHidden).mockReturnValue(true);
    const { track } = classesOf({ value: 40, className: "transition-colors" });
    expect(track).toContain("transition-none");
    expect(track).not.toContain("transition-colors");
  });

  it("does not ease the fill when the caller moves the value itself", () => {
    const { fill } = classesOf({ value: 40, easeFill: false });
    expect(fill).not.toContain("transition-[width]");
  });

  it("keeps the gradient of a hidden page", () => {
    vi.mocked(usePageHidden).mockReturnValue(true);
    expect(classesOf({ value: 40 }).fill).toContain("animate-progress-flow");
  });
});
