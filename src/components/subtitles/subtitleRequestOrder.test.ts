/** The order of the requests of the subtitle window (ADR 095, "The order"). */

import { describe, expect, it } from "vitest";
import { createSubtitleRequestOrder } from "./subtitleRequestOrder";

function setUp() {
  const order = createSubtitleRequestOrder();
  const runs: string[] = [];
  /** The ends of the requests that gave a promise, by their names. */
  const ends = new Map<string, (goesOn: boolean) => void>();
  return {
    order,
    runs,
    /** Adds a request that ends at once. */
    add: (name: string) => {
      order.add(() => {
        runs.push(name);
        return null;
      });
    },
    /** Adds a request that ends with `end`. */
    addLong: (name: string) => {
      order.add(() => {
        runs.push(name);
        return new Promise((resolve) => ends.set(name, resolve));
      });
    },
    end: async (name: string, goesOn: boolean) => {
      ends.get(name)?.(goesOn);
      await Promise.resolve();
    },
  };
}

describe("createSubtitleRequestOrder", () => {
  it("runs each request at once while none is open", () => {
    const { order, runs, add } = setUp();
    add("jump");
    add("action");
    expect(runs).toEqual(["jump", "action"]);
    expect(order.isBusy()).toBe(false);
  });

  it("runs the requests that wait in their order, until one of them is open", async () => {
    const { order, runs, add, addLong, end } = setUp();
    addLong("edit");
    add("undo");
    addLong("delete");
    add("jump");
    add("export");
    expect(runs).toEqual(["edit"]);
    expect(order.isBusy()).toBe(true);

    await end("edit", true);
    expect(runs).toEqual(["edit", "undo", "delete"]);
    expect(order.isBusy()).toBe(true);
    // This one comes after the two that wait.
    add("redo");

    await end("delete", true);
    expect(runs).toEqual(["edit", "undo", "delete", "jump", "export", "redo"]);
    expect(order.isBusy()).toBe(false);
  });

  it("drops the requests that wait for one that failed, and runs a later one", async () => {
    const { order, runs, add, addLong, end } = setUp();
    addLong("edit");
    add("undo");
    addLong("delete");
    await end("edit", false);
    expect(runs).toEqual(["edit"]);
    expect(order.isBusy()).toBe(false);
    add("jump");
    expect(runs).toEqual(["edit", "jump"]);
  });
});
