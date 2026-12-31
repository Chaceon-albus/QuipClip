import { useEffect } from "react";
import { useContextMenuPolicy } from "@/components/layout/useContextMenuPolicy";
import { startPageDropGuard } from "@/components/settings/pageDropGuard";
import { usePreferenceSync } from "@/features/settings/preferenceSync";
import { AiWindow } from "./AiWindow";

/**
 * The root of the AI window. `main.tsx` renders it instead of `App` in the window with the label
 * `ai`, from the same entry chunk (ADR 032).
 *
 * It mounts what the window needs and nothing of the editor, as the root of the Settings window does
 * (ADR 038). The page reaches no project data: it only controls the local MCP server of Rust.
 */
export function AiWindowRoot() {
  // The web view opens no context menu of its own.
  useContextMenuPolicy();
  // The Settings window changes the theme and the language.
  usePreferenceSync();
  // A file dropped on this window must not replace the page.
  useEffect(() => startPageDropGuard(document), []);

  return <AiWindow />;
}
