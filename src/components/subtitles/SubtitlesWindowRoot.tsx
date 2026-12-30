import { useEffect } from "react";
import { useContextMenuPolicy } from "@/components/layout/useContextMenuPolicy";
import { startPageDropGuard } from "@/components/settings/pageDropGuard";
import { usePreferenceSync } from "@/features/settings/preferenceSync";
import { SubtitlesWindow } from "./SubtitlesWindow";

/**
 * The root of the subtitle window (ADR 091). `main.tsx` renders it instead of `App` in the window
 * with the label `subtitles`, from the same entry chunk (ADR 032).
 *
 * It mounts what the window needs and nothing of the editor, as the root of the Settings window does
 * (ADR 038). The main window owns the subtitles, the playback and the timeline, and this page
 * reaches it only through the commands of the subtitle window. An import and an export also go
 * through the main window, and Rust reads and writes the files (ADR 094). An edit and a deletion of a
 * subtitle are requests to the main window too (ADR 095), and so is the open of its Recognize Speech dialog
 * (ADR 111). The page reads no settings file and starts no capability probe, because it shows neither.
 */
export function SubtitlesWindowRoot() {
  // The web view opens no context menu of its own. The list opens the menu of a subtitle.
  useContextMenuPolicy();
  // The Settings window changes the theme and the language.
  usePreferenceSync();
  // A file dropped on this window must not replace the page.
  useEffect(() => startPageDropGuard(document), []);

  return <SubtitlesWindow />;
}
