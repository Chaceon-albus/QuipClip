import { useId } from "react";
import { useTranslation } from "react-i18next";
import { CaptionsIcon } from "lucide-react";
import { preventFocusOnMouseDown } from "@/components/common/preventFocusOnMouseDown";
import { ShortcutTooltipContent } from "@/components/common/ShortcutTooltipContent";
import { isPageOverlayOpen } from "@/components/layout/nativeContextMenuState";
import { useSubtitledVideos } from "@/components/speech/saveSubtitlesDialogPage";
import { subtitlesWindow } from "@/components/speech/subtitlesWindowPage";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipTrigger } from "@/components/ui/tooltip";
import { isSpeechPlatform } from "@/lib/platform";
import { presentSubtitlesButton } from "./subtitlesButtonModel";

/**
 * Opens the subtitle window, or brings the open one forward. It does nothing while an overlay of
 * the page owns the commands. Export Frame has the same rule.
 */
const openSubtitles = () => {
  if (!isPageOverlayOpen()) {
    void subtitlesWindow.open();
  }
};

/**
 * The Subtitles button (ADR 091), on macOS and Windows only (ADR 092). It has no key, so its
 * tooltip has no key chip. The span is the tooltip trigger while the button is disabled, as for
 * Export Frame.
 */
export function SubtitlesButton() {
  const { t } = useTranslation();
  const videos = useSubtitledVideos();
  const reasonId = useId();
  const button = presentSubtitlesButton(isSpeechPlatform(), videos.length);
  if (!button.shown) {
    return null;
  }
  const label = t("transport.action.subtitles");
  const reason = button.reasonKey === null ? null : t(button.reasonKey);
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span className="inline-flex">
          <Button
            variant="tool-ghost"
            size="tool-icon"
            disabled={!button.enabled}
            onMouseDown={preventFocusOnMouseDown}
            onClick={openSubtitles}
            aria-label={label}
            aria-describedby={reason === null ? undefined : reasonId}
          >
            <CaptionsIcon className="size-4" />
          </Button>
          {reason === null ? null : (
            <span id={reasonId} className="sr-only">
              {reason}
            </span>
          )}
        </span>
      </TooltipTrigger>
      <ShortcutTooltipContent label={label} reason={reason} />
    </Tooltip>
  );
}
