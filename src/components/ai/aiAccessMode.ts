/** The access modes of the AI window: three presets of the grants, and the free choice. */

import {
  MCP_GRANTS,
  NO_MCP_GRANTS,
  type McpGrant,
  type McpGrants,
} from "@/features/mcp/types";

/** The modes in the order of the selector. */
export const AI_ACCESS_MODES = ["readOnly", "assist", "full", "custom"] as const;

export type AiAccessMode = (typeof AI_ACCESS_MODES)[number];

export type AiAccessPreset = Exclude<AiAccessMode, "custom">;

/**
 * All that each preset gives besides the read of the project. `assist` needs no folder: it writes no
 * file, and its export stops at the dialog.
 */
export const AI_ACCESS_PRESETS: Readonly<Record<AiAccessPreset, McpGrants>> = {
  readOnly: NO_MCP_GRANTS,
  assist: {
    ...NO_MCP_GRANTS,
    media: true,
    control: true,
    edit: true,
    export: true,
    recognize: true,
  },
  full: {
    media: true,
    control: true,
    edit: true,
    export: true,
    files: true,
    save: true,
    recognize: true,
    render: true,
  },
};

export interface AiAccessGroup {
  readonly id: "content" | "editing" | "files" | "export";
  readonly grants: readonly McpGrant[];
}

/** The grants of the free choice, in pairs that belong together. */
export const AI_ACCESS_GROUPS: readonly AiAccessGroup[] = [
  { id: "content", grants: ["media", "recognize"] },
  { id: "editing", grants: ["control", "edit"] },
  { id: "files", grants: ["files", "save"] },
  { id: "export", grants: ["export", "render"] },
];

/** What the mode depends on. The grants are the only record of what the next start gives. */
export interface AiAccessChoice {
  readonly choices: McpGrants;
  /** True from the selection of `custom` until the user selects a preset or the choices end. */
  readonly isCustom: boolean;
}

/**
 * The mode that shows for `choice`. A free choice stays one also when its grants are those of a preset.
 * Grants of no preset are always a free choice, so no preset can hide them.
 */
export function accessModeOf({ choices, isCustom }: AiAccessChoice): AiAccessMode {
  if (isCustom) {
    return "custom";
  }
  return (
    AI_ACCESS_MODES.find(
      (mode) =>
        mode !== "custom" &&
        MCP_GRANTS.every((grant) => AI_ACCESS_PRESETS[mode][grant] === choices[grant]),
    ) ?? "custom"
  );
}

/** The choice after the user selected `mode`. A preset replaces all grants, and `custom` keeps them. */
export function choiceForMode(mode: AiAccessMode, choices: McpGrants): AiAccessChoice {
  return mode === "custom"
    ? { choices, isCustom: true }
    : { choices: AI_ACCESS_PRESETS[mode], isCustom: false };
}
