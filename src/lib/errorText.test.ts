import { describe, expect, it } from "vitest";
import { errorText } from "./errorText";

describe("errorText", () => {
  it("is the message of an error, and the text of another value", () => {
    expect(errorText(new TypeError("no permission"))).toBe("no permission");
    expect(errorText("a rejected command")).toBe("a rejected command");
    expect(errorText(undefined)).toBe("undefined");
  });

  it("does not throw for a value that has no text", () => {
    const text = "The thrown value has no text.";
    expect(errorText(Object.create(null))).toBe(text);
    expect(errorText({ toString: null, valueOf: null })).toBe(text);
    expect(
      errorText(
        Object.defineProperty(new Error("hidden"), "message", {
          get: () => {
            throw new Error("no message");
          },
        }),
      ),
    ).toBe(text);
  });
});
