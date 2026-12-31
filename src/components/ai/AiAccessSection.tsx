import { useId } from "react";
import { useTranslation } from "react-i18next";
import { MCP_GRANTS, type McpGrant, type McpGrants } from "@/features/mcp/types";
import {
  accessModeOf,
  AI_ACCESS_GROUPS,
  AI_ACCESS_MODES,
  type AiAccessMode,
} from "./aiAccessMode";
import type { AiWindowController, AiWindowState } from "./aiWindowController";
import {
  accessModeDetailId,
  accessModeLabelId,
  automationNoteId,
  grantDetailId,
  grantLabelId,
  hasAutomationNote,
} from "./aiWindowPresenter";

export interface AiAccessSectionProps {
  /** The choices for the next start. */
  readonly state: Pick<AiWindowState, "choices" | "isCustom">;
  readonly isLocked: boolean;
  /**
   * The id of the text that is true for each mode. The functions of `aiWindowPresenter.ts` make the
   * other ids from it.
   */
  readonly scopeId: string;
  readonly actions: Pick<AiWindowController, "setAccessMode" | "setGrant">;
}

/**
 * What AI tools can do besides reading the project (ADR 119, ADR 121). The user selects a mode before
 * the start, and the text below it tells its risk. Render the section only with the status of a server
 * that is off.
 */
export function AiAccessSection({
  state,
  isLocked,
  scopeId,
  actions,
}: AiAccessSectionProps) {
  const { t } = useTranslation();
  const titleId = useId();
  const { choices } = state;
  const mode = accessModeOf(state);
  return (
    <div className="space-y-2 text-xs text-muted-foreground">
      <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
        <h2 id={titleId} className="text-sm font-medium text-foreground">
          {t("aiWindow.access.title")}
        </h2>
        <p id={scopeId}>{t("aiWindow.access.scope")}</p>
      </div>
      <ModeSelector
        selected={mode}
        isLocked={isLocked}
        titleId={titleId}
        scopeId={scopeId}
        onSelect={actions.setAccessMode}
      />
      <p id={accessModeDetailId(scopeId)}>
        {/* Only the text of `custom` has the count, because its checkboxes can need a scroll. */}
        {t(`aiWindow.access.modes.${mode}.detail`, {
          selected: MCP_GRANTS.filter((grant) => choices[grant]).length,
          total: MCP_GRANTS.length,
        })}
      </p>
      {mode === "custom" ? (
        <GrantGroups
          choices={choices}
          isLocked={isLocked}
          scopeId={scopeId}
          onChange={actions.setGrant}
        />
      ) : null}
      {hasAutomationNote(choices) ? (
        <p id={automationNoteId(scopeId)}>{t("aiWindow.access.note")}</p>
      ) : null}
    </div>
  );
}

/**
 * The access modes as native radio buttons in one row, or in two rows in a narrow window. Each radio
 * button covers its segment, so it takes the press and draws the focus ring.
 */
function ModeSelector({
  selected,
  isLocked,
  titleId,
  scopeId,
  onSelect,
}: {
  selected: AiAccessMode;
  isLocked: boolean;
  titleId: string;
  scopeId: string;
  onSelect: (mode: AiAccessMode) => void;
}) {
  const { t } = useTranslation();
  const name = useId();
  return (
    <div
      role="radiogroup"
      aria-labelledby={titleId}
      aria-describedby={scopeId}
      className="grid grid-cols-4 rounded-lg bg-muted p-[3px] max-[500px]:grid-cols-2"
    >
      {AI_ACCESS_MODES.map((mode) => (
        <label
          key={mode}
          className="relative flex min-h-6 items-center justify-center rounded-md border border-transparent px-2 text-center font-medium transition-colors not-has-disabled:hover:text-foreground has-checked:border-primary has-checked:bg-background has-checked:text-foreground has-checked:shadow-sm has-focus-visible:border-transparent has-disabled:opacity-50 dark:has-checked:bg-primary/20"
        >
          <input
            type="radio"
            name={name}
            value={mode}
            checked={mode === selected}
            disabled={isLocked}
            // The text belongs to the selected mode only.
            aria-describedby={
              mode === selected ? accessModeDetailId(scopeId) : undefined
            }
            onChange={() => {
              onSelect(mode);
            }}
            className="absolute inset-0 size-full cursor-pointer appearance-none rounded-md focus-ring outline-none disabled:cursor-default"
          />
          <span id={accessModeLabelId(scopeId, mode)}>
            {t(`aiWindow.access.modes.${mode}.label`)}
          </span>
        </label>
      ))}
    </div>
  );
}

/** The checkboxes of the mode `custom`, in pairs. Each one tells its risk before the choice. */
function GrantGroups({
  choices,
  isLocked,
  scopeId,
  onChange,
}: {
  choices: McpGrants;
  isLocked: boolean;
  scopeId: string;
  onChange: (grant: McpGrant, allowed: boolean) => void;
}) {
  const { t } = useTranslation();
  const baseId = useId();
  return (
    <div className="grid grid-cols-2 gap-x-6 gap-y-3 max-[500px]:grid-cols-1">
      {AI_ACCESS_GROUPS.map(({ id, grants }) => (
        <div
          key={id}
          role="group"
          aria-labelledby={`${baseId}-${id}-group`}
          className="space-y-1"
        >
          <h3 id={`${baseId}-${id}-group`} className="font-medium">
            {t(`aiWindow.access.groups.${id}`)}
          </h3>
          {grants.map((grant) => (
            <div key={grant} className="group/grant flex items-start gap-2">
              <input
                type="checkbox"
                id={`${baseId}-${grant}`}
                className="mt-1 shrink-0 cursor-pointer rounded-sm accent-primary focus-ring outline-none disabled:cursor-default"
                checked={choices[grant]}
                disabled={isLocked}
                aria-describedby={grantDetailId(scopeId, grant)}
                onChange={(event) => {
                  onChange(grant, event.currentTarget.checked);
                }}
              />
              <div className="min-w-0">
                <label
                  htmlFor={`${baseId}-${grant}`}
                  id={grantLabelId(scopeId, grant)}
                  className="cursor-pointer text-sm text-foreground group-has-disabled/grant:cursor-default group-has-disabled/grant:opacity-50"
                >
                  {t(`aiWindow.access.grants.${grant}.label`)}
                </label>
                <p id={grantDetailId(scopeId, grant)}>
                  {t(`aiWindow.access.grants.${grant}.detail`)}
                </p>
              </div>
            </div>
          ))}
        </div>
      ))}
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
  // The small, tight text keeps the access to the project on one line at the initial width of the window.
  const itemClassName =
    "rounded-sm border border-border px-1 text-2xs tracking-tight text-foreground";
  return (
    // The grid puts the hint beside the title. Screen readers hear the permissions before the hint.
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
