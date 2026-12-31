import { useId } from "react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import { MCP_GRANTS, type McpGrants } from "@/features/mcp/types";
import type { AiWindowController } from "./aiWindowController";
import { grantDetailId, grantLabelId } from "./aiWindowPresenter";

export interface AiAccessSectionProps {
  /** The choices for the next start. */
  readonly choices: McpGrants;
  readonly isLocked: boolean;
  /**
   * The id of the text that is true for each choice. `grantLabelId` and `grantDetailId` make the other
   * ids from it.
   */
  readonly scopeId: string;
  readonly actions: Pick<AiWindowController, "setGrant">;
}

/**
 * The switches for what AI tools can do besides reading the project (ADR 119). The user sets them before
 * the start, and each one tells its risk before the choice. Render the section only with the status of a
 * server that is off.
 */
export function AiAccessSection({
  choices,
  isLocked,
  scopeId,
  actions,
}: AiAccessSectionProps) {
  const { t } = useTranslation();
  const titleId = useId();
  const switchId = useId();
  return (
    <div
      role="group"
      aria-labelledby={titleId}
      aria-describedby={scopeId}
      className="space-y-2 text-xs text-muted-foreground"
    >
      <div className="space-y-0.5">
        <h2 id={titleId} className="text-sm font-medium text-foreground">
          {t("aiWindow.access.title")}
        </h2>
        <p id={scopeId}>{t("aiWindow.access.scope")}</p>
      </div>
      {/* Two columns keep all the switches in view at the initial size of the window. */}
      <div className="grid grid-cols-2 gap-x-6 gap-y-2 max-[500px]:grid-cols-1">
        {MCP_GRANTS.map((grant) => (
          <div key={grant} className="space-y-0.5">
            <div className="flex items-center justify-between gap-4">
              <label
                htmlFor={`${switchId}-${grant}`}
                id={grantLabelId(scopeId, grant)}
                className="min-w-0 text-sm text-foreground"
              >
                {t(`aiWindow.access.grants.${grant}.label`)}
              </label>
              <Switch
                id={`${switchId}-${grant}`}
                checked={choices[grant]}
                disabled={isLocked}
                aria-describedby={grantDetailId(scopeId, grant)}
                onCheckedChange={(checked) => {
                  actions.setGrant(grant, checked);
                }}
              />
            </div>
            <p id={grantDetailId(scopeId, grant)}>
              {t(`aiWindow.access.grants.${grant}.detail`)}
            </p>
          </div>
        ))}
      </div>
    </div>
  );
}

/**
 * What the server that runs gives, as a short list above the pairing code. `grants` comes from the status
 * and never from the choices of the window, which can be new while the server is old. The list has
 * `listId`, so the button that copies the prompt can name the access.
 */
export function AiAccessSummary({
  grants,
  listId,
}: {
  grants: McpGrants;
  listId: string;
}) {
  const { t } = useTranslation();
  const titleId = useId();
  // The small, tight text keeps all the items on one line at the initial width of the window.
  const itemClassName =
    "rounded-sm border border-border px-1 text-2xs tracking-tight text-foreground";
  return (
    // The grid shows the last text beside the title. In the page it stays after the list, because the
    // items complete the title.
    <section
      aria-labelledby={titleId}
      className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs text-muted-foreground"
    >
      <h2 id={titleId} className="font-medium text-foreground">
        {t("aiWindow.access.active")}
      </h2>
      <ul id={listId} className="col-span-2 row-start-2 flex flex-wrap gap-1">
        <li className={itemClassName}>{t("aiWindow.access.project")}</li>
        {MCP_GRANTS.filter((grant) => grants[grant]).map((grant) => (
          <li key={grant} data-grant={grant} className={itemClassName}>
            {t(`aiWindow.access.grants.${grant}.label`)}
          </li>
        ))}
      </ul>
      <p className="col-start-2 row-start-1 text-right">
        {t("aiWindow.access.change")}
      </p>
    </section>
  );
}
