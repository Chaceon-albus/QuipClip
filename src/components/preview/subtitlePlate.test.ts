import { afterEach, describe, expect, it, vi } from "vitest";
import { fitSubtitlePlate, SUBTITLE_TEXT_WIDTH_PROPERTY } from "./subtitlePlate";

/** A paragraph, its picture box, and the browser objects that `fitSubtitlePlate` uses. */
function setUp(firstWidth: number) {
  let width = firstWidth;
  const observers = new Set<FakeResizeObserver>();
  const properties = new Map<string, string>();
  const paragraph = {
    style: {
      setProperty: (name: string, value: string) => {
        properties.set(name, value);
      },
    },
  } as unknown as HTMLElement;
  const pictureBox = {} as HTMLElement;

  class FakeResizeObserver {
    readonly targets = new Set<Element>();
    constructor(readonly callback: () => void) {
      observers.add(this);
    }
    observe(target: Element): void {
      this.targets.add(target);
    }
    disconnect(): void {
      this.targets.clear();
    }
  }
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  vi.stubGlobal("document", {
    createRange: () => {
      let selected: unknown = null;
      return {
        selectNodeContents: (node: unknown) => {
          selected = node;
        },
        getBoundingClientRect: () => ({ width: selected === paragraph ? width : 0 }),
      };
    },
  });

  return {
    paragraph,
    pictureBox,
    plateWidth: () => properties.get(SUBTITLE_TEXT_WIDTH_PROPERTY),
    /** Gives the text another width, and reports a new size of `target` and of no other element. */
    resize: (target: HTMLElement, nextWidth: number) => {
      width = nextWidth;
      for (const observer of observers) {
        if (observer.targets.has(target)) {
          observer.callback();
        }
      }
    },
  };
}

describe("fitSubtitlePlate", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("writes the width of the text at once", () => {
    const { paragraph, pictureBox, plateWidth } = setUp(120.5);
    fitSubtitlePlate(paragraph, pictureBox);
    expect(plateWidth()).toBe("120.5px");
  });

  it("writes the new width when the size of the paragraph changes", () => {
    const { paragraph, pictureBox, plateWidth, resize } = setUp(120);
    fitSubtitlePlate(paragraph, pictureBox);
    resize(paragraph, 240);
    expect(plateWidth()).toBe("240px");
  });

  it("writes the new width when only the size of the picture box changes", () => {
    const { paragraph, pictureBox, plateWidth, resize } = setUp(432);
    fitSubtitlePlate(paragraph, pictureBox);
    resize(pictureBox, 432.86);
    expect(plateWidth()).toBe("432.86px");
  });

  it("writes nothing after the stop", () => {
    const { paragraph, pictureBox, plateWidth, resize } = setUp(120);
    const stop = fitSubtitlePlate(paragraph, pictureBox);
    stop();
    resize(paragraph, 240);
    resize(pictureBox, 240);
    expect(plateWidth()).toBe("120px");
  });
});
