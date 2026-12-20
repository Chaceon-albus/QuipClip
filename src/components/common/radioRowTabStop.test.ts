import { describe, expect, it } from "vitest";
import { radioRowTabStop } from "./radioRowTabStop";

describe("radioRowTabStop", () => {
  it("puts the checked row in the Tab order, also when it is not the first", () => {
    expect(
      radioRowTabStop([
        { id: "a", selected: false },
        { id: "b", selected: true },
        { id: "c", selected: false },
      ]),
    ).toBe("b");
  });

  it("puts the first row in the Tab order when no row is checked", () => {
    expect(
      radioRowTabStop([
        { id: "a", selected: false },
        { id: "b", selected: false },
      ]),
    ).toBe("a");
  });

  it("gives no row for an empty group", () => {
    expect(radioRowTabStop([])).toBeNull();
  });
});
