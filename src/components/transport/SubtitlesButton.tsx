import { useTranslation } from "react-i18next";
import { ClosedCaption } from "lucide-react";
import { preventFocusOnMouseDown } from "@/components/common/preventFocusOnMouseDown";
import { ShortcutTooltipContent } from "@/components/common/ShortcutTooltipContent";
import { isPageOverlayOpen } from "@/components/layout/nativeContextMenuState";
import { subtitlesWindow } from "@/components/speech/subtitlesWindowPage";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipTrigger } from "@/components/ui/tooltip";
import { isSpeechPlatform } from "@/lib/platform";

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
 * The Subtitles button (ADR 091), on macOS and Windows only (ADR 092). It is always enabled there
 * (ADR 094): with no subtitle, the window says how to get subtitles. It has no key, so its tooltip
 * has no key chip.
 *
 * The glyph is the usual CC sign, and the button has no label in view. The glyph is 20 px and not the
 * 16 px of the other icons, so its two letters stay legible. The button keeps its 40 px.
 */
export function SubtitlesButton() {
  const { t } = useTranslation();
  if (!isSpeechPlatform()) {
    return null;
  }
  const label = t("transport.action.subtitles");
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="tool-ghost"
          size="tool-icon"
          onMouseDown={preventFocusOnMouseDown}
          onClick={openSubtitles}
          aria-label={label}
        >
          <ClosedCaption className="size-5" />
        </Button>
      </TooltipTrigger>
      <ShortcutTooltipContent label={label} />
    </Tooltip>
  );
}
