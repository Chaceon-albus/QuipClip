import { useId } from "react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import type { AiWindowController } from "./aiWindowController";

export interface AiMediaSectionProps {
  /** The access of the server that runs, or the choice for the next start. */
  readonly isAllowed: boolean;
  readonly isRunning: boolean;
  readonly isLocked: boolean;
  /** The id of the text that tells what the access gives. */
  readonly warningId: string;
  readonly actions: Pick<AiWindowController, "setMediaAccess">;
}

/**
 * The switch that lets AI tools read pictures and audio. The user sets it before the start, and it shows
 * the access of the server while one runs. The warning is there before the choice and as long as the
 * access is, and only a server without the access hides it. Render the section only with a status.
 */
export function AiMediaSection({
  isAllowed,
  isRunning,
  isLocked,
  warningId,
  actions,
}: AiMediaSectionProps) {
  const { t } = useTranslation();
  const switchId = useId();
  const lockedId = useId();
  const hasWarning = isAllowed || !isRunning;
  return (
    <div className="space-y-1.5 text-xs text-muted-foreground">
      <div className="flex items-center justify-between gap-4">
        <label htmlFor={switchId} className="text-sm text-foreground">
          {t("aiWindow.media.allow")}
        </label>
        <Switch
          id={switchId}
          checked={isAllowed}
          disabled={isLocked}
          aria-describedby={[hasWarning ? warningId : null, isRunning ? lockedId : null]
            .filter((id) => id !== null)
            .join(" ")}
          onCheckedChange={actions.setMediaAccess}
        />
      </div>
      {hasWarning ? <p id={warningId}>{t("aiWindow.media.warning")}</p> : null}
      {isRunning ? <p id={lockedId}>{t("aiWindow.media.locked")}</p> : null}
    </div>
  );
}
