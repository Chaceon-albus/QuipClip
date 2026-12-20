import { describe, expect, it } from "vitest";
import { createProjectSaveErrorStore } from "./saveErrorStore";

describe("the save error store", () => {
  it("counts each reported error, and the count stays when the user closes the dialog (ADR 089)", () => {
    const store = createProjectSaveErrorStore();
    expect(store.getState()).toMatchObject({ error: null, failures: 0 });

    store.getState().report({ kind: "noClip" });
    store.getState().report({ kind: "invalidName", path: "/p/cut.txt" });
    expect(store.getState()).toMatchObject({
      error: { kind: "invalidName", path: "/p/cut.txt" },
      failures: 2,
    });

    store.getState().dismiss();
    expect(store.getState()).toMatchObject({ error: null, failures: 2 });
  });
});
