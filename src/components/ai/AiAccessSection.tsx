import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import {
  MCP_AUTOMATION_GRANTS,
  MCP_GRANTS,
  MCP_PROJECT_GRANTS,
  mcpFoldersFor,
  type McpFolder,
  type McpGrant,
  type McpGrants,
} from "@/features/mcp/types";
import { cn } from "@/lib/utils";
import { INITIAL_AUTOMATION_VIEW, settleAutomationView } from "./aiAutomationView";
import type { AiWindowController, AiWindowState } from "./aiWindowController";
import {
  automationNoteId,
  folderLabelId,
  folderPathId,
  grantDetailId,
  grantLabelId,
} from "./aiWindowPresenter";
import { DisclosureSummary, LockableButton, Row } from "./AiWindowParts";

export interface AiAccessSectionProps {
  /** The choices for the next start, with their folders. */
  readonly state: Pick<
    AiWindowState,
    "choices" | "folders" | "choosingFolder" | "folderFailure" | "blockedStarts"
  >;
  readonly isLocked: boolean;
  /**
   * The id of the text that is true for each choice. The functions of `aiWindowPresenter.ts` make the
   * other ids from it.
   */
  readonly scopeId: string;
  readonly actions: Pick<AiWindowController, "setGrant" | "chooseFolder">;
}

/**
 * The switches for what AI tools can do besides reading the project (ADR 119, ADR 121). The user sets
 * them before the start, and each one tells its risk before the choice. Render the section only with the
 * status of a server that is off.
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
      <GrantSwitches
        grants={MCP_PROJECT_GRANTS}
        choices={choices}
        isLocked={isLocked}
        scopeId={scopeId}
        onChange={actions.setGrant}
      />
      <AutomationSection
        state={state}
        isLocked={isLocked}
        scopeId={scopeId}
        actions={actions}
      />
    </div>
  );
}

/** The switches of `grants`. Two columns keep them in view at the initial size of the window. */
function GrantSwitches({
  grants,
  choices,
  isLocked,
  scopeId,
  onChange,
}: {
  grants: readonly McpGrant[];
  choices: McpGrants;
  isLocked: boolean;
  scopeId: string;
  onChange: (grant: McpGrant, allowed: boolean) => void;
}) {
  const { t } = useTranslation();
  const switchId = useId();
  return (
    <div className="grid grid-cols-2 gap-x-6 gap-y-2 max-[500px]:grid-cols-1">
      {grants.map((grant) => (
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
                onChange(grant, checked);
              }}
            />
          </div>
          <p id={grantDetailId(scopeId, grant)}>
            {t(`aiWindow.access.grants.${grant}.detail`)}
          </p>
        </div>
      ))}
    </div>
  );
}

/**
 * The access to files and the work without the user, behind a title that starts closed. While it is
 * closed, the title has the number of the choices in it, so no choice is out of sight. The row of a
 * folder shows while a choice needs the folder.
 */
function AutomationSection({
  state,
  isLocked,
  scopeId,
  actions,
}: AiAccessSectionProps) {
  const { t } = useTranslation();
  const [shown, setShown] = useState(INITIAL_AUTOMATION_VIEW);
  const view = settleAutomationView(shown, state.blockedStarts);
  if (view !== shown) {
    setShown(view);
  }
  const { choices, folders, choosingFolder, folderFailure } = state;
  const number = MCP_AUTOMATION_GRANTS.filter((grant) => choices[grant]).length;
  return (
    <details
      open={view.isOpen}
      className="group"
      onToggle={(event) => {
        const isOpen = event.currentTarget.open;
        setShown((current) => ({ ...current, isOpen }));
      }}
    >
      <DisclosureSummary>
        {t("aiWindow.access.automation.title")}
        {number === 0 ? null : (
          <>
            {/* The space keeps the two texts apart in the name of the title. */}{" "}
            <span className="rounded-sm border border-border px-1 text-2xs tracking-tight text-foreground group-open:hidden">
              {t("aiWindow.access.automation.chosen", { number: String(number) })}
            </span>
          </>
        )}
      </DisclosureSummary>
      <div className="mt-2 space-y-2">
        <GrantSwitches
          grants={MCP_AUTOMATION_GRANTS}
          choices={choices}
          isLocked={isLocked}
          scopeId={scopeId}
          onChange={actions.setGrant}
        />
        {mcpFoldersFor(choices).map((folder) => (
          <FolderRow
            key={folder}
            folder={folder}
            path={folders[folder]}
            hasFailed={folderFailure === folder}
            isChoosing={choosingFolder === folder}
            isLocked={isLocked || choosingFolder !== null}
            scopeId={scopeId}
            onChoose={actions.chooseFolder}
          />
        ))}
        <p id={automationNoteId(scopeId)}>{t("aiWindow.access.automation.note")}</p>
      </div>
    </details>
  );
}

/** A folder with its complete path, and the button that opens the native dialog for it. */
function FolderRow({
  folder,
  path,
  hasFailed,
  isChoosing,
  isLocked,
  scopeId,
  onChoose,
}: {
  folder: McpFolder;
  path: string | null;
  hasFailed: boolean;
  isChoosing: boolean;
  isLocked: boolean;
  scopeId: string;
  onChoose: AiWindowController["chooseFolder"];
}) {
  const { t } = useTranslation();
  const buttonId = useId();
  const labelId = folderLabelId(scopeId, folder);
  const pathId = folderPathId(scopeId, folder);
  return (
    <div className="space-y-1">
      <Row label={t(`aiWindow.folders.${folder}.label`)} labelId={labelId}>
        <p
          id={pathId}
          className={cn(
            "min-w-0 flex-1 wrap-break-word",
            path !== null && "whitespace-pre-wrap text-foreground select-text",
          )}
        >
          {path ?? t("aiWindow.folders.none")}
        </p>
        {/* The name of the folder completes the name of the button, because two rows can show. */}
        <LockableButton
          id={buttonId}
          variant="outline"
          size="sm"
          aria-labelledby={`${buttonId} ${labelId}`}
          aria-describedby={pathId}
          aria-busy={isChoosing}
          isLocked={isLocked}
          onClick={() => {
            void onChoose(folder, t(`aiWindow.folders.${folder}.dialog`));
          }}
        >
          {t("aiWindow.folders.choose")}
        </LockableButton>
      </Row>
      {hasFailed ? (
        <p role="alert" className="text-destructive">
          {t("aiWindow.folders.failed")}
        </p>
      ) : null}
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
