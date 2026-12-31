import { describe, expect, it, vi } from "vitest";
import type { InvokeFn } from "@/lib/ipc";
import capability from "../../../src-tauri/capabilities/ai.json";
import { pickMcpFolder } from "./folderDialog";

/** An `invoke` that gives `answer`. */
function answering(answer: unknown) {
  return vi.fn((_command: string, _args?: Record<string, unknown>) =>
    Promise.resolve(answer),
  );
}

const asInvoke = (invoke: unknown) => invoke as InvokeFn;

describe("pickMcpFolder", () => {
  it("asks Rust for one folder, and keeps its path as it is", async () => {
    for (const path of ["/Users/a/My Clips ", "C:\\素材", "\\\\server\\share"]) {
      const invoke = answering(path);
      await expect(pickMcpFolder("Choose", asInvoke(invoke))).resolves.toEqual({
        kind: "picked",
        path,
      });
      expect(invoke.mock.calls).toEqual([["choose_mcp_folder", { title: "Choose" }]]);
    }
  });

  it("tells a cancel and a dialog that did not open apart", async () => {
    for (const answer of [null, undefined, "", "  ", ["/Users/a"]]) {
      await expect(
        pickMcpFolder("Choose", asInvoke(answering(answer))),
      ).resolves.toEqual({ kind: "cancelled" });
    }
    const reject = () => Promise.reject(new Error("no"));
    await expect(pickMcpFolder("Choose", asInvoke(reject))).resolves.toEqual({
      kind: "failed",
    });
  });

  it("has the permission for this command, and none of the dialog plugin", () => {
    // `open` of the plugin adds a chosen folder to the scope of the asset protocol (ADR 003).
    expect(capability.permissions).toContain("allow-choose-mcp-folder");
    expect(capability.permissions.filter((name) => name.startsWith("dialog:"))).toEqual(
      [],
    );
  });
});
