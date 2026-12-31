import { useEffect, useId } from "react";
import { useTranslation } from "react-i18next";
import { Sparkles } from "lucide-react";
import { preventFocusOnMouseDown } from "@/components/common/preventFocusOnMouseDown";
import { ShortcutTooltipContent } from "@/components/common/ShortcutTooltipContent";
import { isPageOverlayOpen } from "@/components/layout/nativeContextMenuState";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipTrigger } from "@/components/ui/tooltip";
import { openAiWindow } from "@/features/mcp/client";
import { mcpStatusMonitor, useMcpStatus } from "@/features/mcp/statusMonitor";
import { cn } from "@/lib/utils";
import { AI_STATE_KEYS, aiIndicatorOf } from "./aiButtonModel";

/**
 * Opens the AI window, or brings the open one forward. It does nothing while an overlay of the page
 * owns the commands. The Subtitles button has the same rule.
 */
const openAi = () => {
  if (!isPageOverlayOpen()) {
    void openAiWindow();
  }
};

/**
 * The AI button. It needs no source, so it is always enabled, and it has no key. Its label is always
 * in view beside the icon. Like the Subtitles button, it has no border and no fill at rest.
 *
 * A dot at the icon shows that the local MCP server runs, that it starts, stops or changes its token,
 * or that it failed. The second line of the tooltip says the same, and it is the description of the
 * button. The dot is out of the flow, so it does not change the size of the button. With its ring it
 * ends 4 px past the icon, and the label starts 6 px past it, so the dot never covers the label. This
 * button is the one mount of the status monitor in the main window.
 */
export function AiButton() {
  const { t } = useTranslation();
  const stateId = useId();
  const indicator = useMcpStatus(aiIndicatorOf);
  useEffect(() => mcpStatusMonitor.start(), []);

  const label = t("transport.action.ai");
  const stateText = t(AI_STATE_KEYS[indicator]);
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span className="inline-flex">
          <Button
            variant="tool-ghost"
            size="tool-row"
            className="min-w-14 gap-1.5 px-2"
            onMouseDown={preventFocusOnMouseDown}
            onClick={openAi}
            aria-label={label}
            aria-describedby={stateId}
          >
            <span className="relative inline-flex">
              <Sparkles className="size-4" />
              {/* The ring takes the background of the bar at rest, then the hover and press fills of
                  the button, so it reads as a gap around the dot. */}
              {indicator === "off" ? null : (
                <span
                  aria-hidden="true"
                  data-indicator={indicator}
                  className={cn(
                    "absolute -top-0.5 -right-0.5 size-2 rounded-full ring-2 ring-background group-hover/button:ring-tool-ghost-hover group-active/button:ring-tool-ghost-active",
                    indicator === "running" && "bg-success",
                    indicator === "busy" && "bg-info motion-safe:animate-pulse",
                    indicator === "error" && "bg-destructive",
                  )}
                />
              )}
            </span>
            <span className="text-xs font-semibold">{label}</span>
          </Button>
          <span id={stateId} className="sr-only">
            {stateText}
          </span>
        </span>
      </TooltipTrigger>
      <ShortcutTooltipContent label={label} reason={stateText} />
    </Tooltip>
  );
}
