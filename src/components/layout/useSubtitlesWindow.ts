import { useEffect } from "react";
import {
  subtitlesWindow,
  takesSubtitlesWindowInput,
} from "@/components/speech/subtitlesWindowPage";
import { subtitlesWindowRequests } from "@/components/speech/subtitlesWindowRequestsPage";
import {
  startSubtitleJumpListener,
  startSubtitlesRequestListener,
  startSubtitlesShortcutListener,
  type SubtitlesShortcut,
} from "@/features/speech/subtitlesWindow";
import { isSpeechPlatform } from "@/lib/platform";
import { runShortcutAction } from "./useKeyboardShortcuts";

/**
 * Runs the action of a key press of the subtitle window (ADR 091), as the window keyboard layer
 * does for the same action. It does nothing while a dialog, a menu or a file dialog of the main
 * window is open. The page of the subtitle window applied the rule of a repeated key before it
 * sent the action.
 */
export function runSubtitlesWindowShortcut({
  action,
  repeat,
}: SubtitlesShortcut): void {
  if (takesSubtitlesWindowInput()) {
    runShortcutAction(action, { repeat });
  }
}

/**
 * Hears the jumps, the actions and the requests (ADR 094, ADR 095) of the subtitle window. Mount it
 * once, in the application shell. Only macOS and Windows have the window, because only they recognize
 * speech (ADR 092).
 *
 * A dialog, a menu or a file dialog of the main window stops a jump and an action. The server of the
 * requests says what stops a request (`subtitlesWindowRequests.ts`).
 */
export function useSubtitlesWindow(): void {
  useEffect(() => {
    if (!isSpeechPlatform()) {
      return undefined;
    }
    const releases = [
      startSubtitleJumpListener({ onJump: subtitlesWindow.jump }),
      startSubtitlesShortcutListener({ onShortcut: runSubtitlesWindowShortcut }),
      startSubtitlesRequestListener({
        onRequest: (number) => void subtitlesWindowRequests.serve(number),
      }),
    ];
    return () => {
      for (const release of releases) {
        release();
      }
    };
  }, []);
}
