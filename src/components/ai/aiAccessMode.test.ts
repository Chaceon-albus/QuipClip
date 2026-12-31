import { describe, expect, it } from "vitest";
import { MCP_GRANTS, mcpFoldersFor, NO_MCP_GRANTS } from "@/features/mcp/types";
import {
  accessModeOf,
  AI_ACCESS_GROUPS,
  AI_ACCESS_MODES,
  AI_ACCESS_PRESETS,
  choiceForMode,
} from "./aiAccessMode";

describe("the access modes", () => {
  it("give exactly these grants", () => {
    const given = Object.entries(AI_ACCESS_PRESETS).map(([mode, grants]) => [
      mode,
      MCP_GRANTS.filter((grant) => grants[grant]),
    ]);
    expect(given).toEqual([
      ["readOnly", []],
      ["assist", ["media", "control", "edit", "export", "recognize"]],
      ["full", [...MCP_GRANTS]],
    ]);
  });

  it("need folders only for the full workflow", () => {
    expect(mcpFoldersFor(AI_ACCESS_PRESETS.readOnly)).toEqual([]);
    expect(mcpFoldersFor(AI_ACCESS_PRESETS.assist)).toEqual([]);
    expect(mcpFoldersFor(AI_ACCESS_PRESETS.full)).toEqual(["input", "output"]);
  });

  it("replace each older choice, and never add to it", () => {
    for (const mode of ["readOnly", "assist", "full"] as const) {
      for (const before of [
        ...Object.values(AI_ACCESS_PRESETS),
        { ...NO_MCP_GRANTS, files: true, render: true },
      ]) {
        const choice = choiceForMode(mode, before);
        expect(choice).toEqual({ choices: AI_ACCESS_PRESETS[mode], isCustom: false });
        expect(accessModeOf(choice)).toBe(mode);
      }
    }
  });

  it("keep the grants in a free choice, which stays one with the grants of a preset", () => {
    for (const choices of Object.values(AI_ACCESS_PRESETS)) {
      const choice = choiceForMode("custom", choices);
      expect(choice).toEqual({ choices, isCustom: true });
      expect(accessModeOf(choice)).toBe("custom");
    }
  });

  it("never show a preset for grants that it does not give", () => {
    const choices = { ...AI_ACCESS_PRESETS.assist, render: true };
    expect(accessModeOf({ choices, isCustom: false })).toBe("custom");
  });

  it("have each grant in one pair of the free choice", () => {
    expect(AI_ACCESS_MODES).toEqual(["readOnly", "assist", "full", "custom"]);
    const grants = AI_ACCESS_GROUPS.flatMap((group) => group.grants);
    expect(grants).toHaveLength(MCP_GRANTS.length);
    expect(new Set(grants)).toEqual(new Set(MCP_GRANTS));
  });
});
