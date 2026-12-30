import type * as React from "react";
import { createElement, useSyncExternalStore } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  isPageHidden,
  subscribeToPageVisibility,
  usePageHidden,
} from "./usePageHidden";

// The render to a string reads the server snapshot. This mock reads the snapshot of the page instead.
vi.mock("react", async (importOriginal) => ({
  ...(await importOriginal<typeof React>()),
  useSyncExternalStore: vi.fn((_subscribe: unknown, read: () => unknown) => read()),
}));

function Probe() {
  return usePageHidden() ? "hidden" : "visible";
}

class FakeDocument extends EventTarget {
  visibilityState: DocumentVisibilityState = "visible";

  change(state: DocumentVisibilityState): void {
    this.visibilityState = state;
    this.dispatchEvent(new Event("visibilitychange"));
  }
}

describe("the visibility of the page", () => {
  let page: FakeDocument;

  beforeEach(() => {
    page = new FakeDocument();
    vi.stubGlobal("document", page);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("reads the state of the page at each call", () => {
    expect(isPageHidden()).toBe(false);
    page.change("hidden");
    expect(isPageHidden()).toBe(true);
    page.change("visible");
    expect(isPageHidden()).toBe(false);
  });

  it("reports each change, with the new state already readable", () => {
    const states: boolean[] = [];
    subscribeToPageVisibility(() => {
      states.push(isPageHidden());
    });
    page.change("hidden");
    page.change("visible");
    expect(states).toEqual([true, false]);
  });

  it("reports nothing after the subscription ends", () => {
    const onChange = vi.fn();
    const stop = subscribeToPageVisibility(onChange);
    stop();
    page.change("hidden");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("gives the hook the state and the changes of the page", () => {
    expect(renderToStaticMarkup(createElement(Probe))).toBe("visible");
    page.change("hidden");
    expect(renderToStaticMarkup(createElement(Probe))).toBe("hidden");
    expect(useSyncExternalStore).toHaveBeenLastCalledWith(
      subscribeToPageVisibility,
      isPageHidden,
      expect.any(Function),
    );
  });
});
