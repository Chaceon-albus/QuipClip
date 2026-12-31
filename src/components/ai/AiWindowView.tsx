import { useEffect, useId, useRef } from "react";
import { useTranslation } from "react-i18next";
import { TriangleAlert } from "lucide-react";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { Notice } from "@/components/common/Notice";
import { Switch } from "@/components/ui/switch";
import type { McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import {
  MCP_AUTOMATION_GRANTS,
  MCP_GRANTS,
  mcpFoldersFor,
  mcpGrantsOf,
} from "@/features/mcp/types";
import { cn } from "@/lib/utils";
import { AiAccessSection, AiAccessSummary } from "./AiAccessSection";
import { AiManualSection } from "./AiManualSection";
import { AiPairingSection } from "./AiPairingSection";
import {
  isAiCopyLocked,
  isGrantChoiceLocked,
  type AiWindowController,
  type AiWindowState,
} from "./aiWindowController";
import {
  automationNoteId,
  folderLabelId,
  folderPathId,
  grantDetailId,
  grantLabelId,
  presentAiProblem,
  presentAiStatus,
  type AiStatusTone,
} from "./aiWindowPresenter";

const STATUS_DOT_CLASSES: Readonly<Record<AiStatusTone, string>> = {
  off: "bg-muted-foreground",
  on: "bg-success",
  busy: "bg-info motion-safe:animate-pulse",
  error: "bg-destructive",
};

export interface AiWindowViewProps {
  readonly view: McpStatusView;
  readonly pairing: McpPairingState;
  readonly state: AiWindowState;
  readonly actions: Pick<
    AiWindowController,
    | "setEnabled"
    | "setGrant"
    | "chooseFolder"
    | "rotateToken"
    | "copy"
    | "copyPrompt"
    | "copySetup"
    | "refreshCode"
    | "disconnect"
    | "setClient"
  >;
}

/**
 * The content of the AI window: the switch with the status beside it, the problem of the last action,
 * the access of the AI tools, the pairing code with the paired clients, and the section for the manual
 * setup. The code shows only while the server runs. The access is a list while the server runs, and
 * switches while it is off. It shows only with a status: without one, the server can still give an
 * access that the window does not know of.
 *
 * The view has the height of its content. The window around it owns the size and the scrolling.
 *
 * The switch and Regenerate stay enabled while an action runs, because a disabled control loses the
 * keyboard focus. The controller ignores a second press. They also stay enabled during a copy, so the
 * user can end the access at once.
 *
 * The buttons that need the code or the token, and the menus of the AI tools, are locked during a copy
 * and while the server changes (`isAiCopyLocked`).
 */
export function AiWindowView({ view, pairing, state, actions }: AiWindowViewProps) {
  const { t } = useTranslation();
  const translate = t as (key: string, options?: Record<string, string>) => string;
  const switchId = useId();
  const statusId = useId();
  const privacyId = useId();
  const scopeId = useId();
  const accessListId = useId();
  const problemRef = useRef<HTMLDivElement>(null);

  const { status } = view;
  const { action, copied, pairingDone } = state;
  const isRunning = status?.running === true;
  const isLocked = isAiCopyLocked(view, state);
  const isOn =
    action === "enabling" ? true : action === "disabling" ? false : isRunning;
  // The texts are below the switch, so the focus alone must tell what the user allows. The texts of the
  // choices are there only with the status of a server that is off. The choices for files and automation
  // are named here also while their section is closed.
  const hasChoices = status !== null && !isRunning;
  const chosen = hasChoices ? MCP_GRANTS.filter((grant) => state.choices[grant]) : [];
  const chosenFolders = hasChoices ? mcpFoldersFor(state.choices) : [];
  const hasAutomation =
    hasChoices && MCP_AUTOMATION_GRANTS.some((grant) => state.choices[grant]);
  const consentIds = [
    privacyId,
    ...(chosen.length === 0 ? [] : [scopeId]),
    // A detail does not name its access, so the label comes first.
    ...chosen.flatMap((grant) => [
      grantLabelId(scopeId, grant),
      grantDetailId(scopeId, grant),
    ]),
    ...chosenFolders.flatMap((folder) => [
      folderLabelId(scopeId, folder),
      folderPathId(scopeId, folder),
    ]),
    ...(hasAutomation ? [automationNoteId(scopeId)] : []),
  ].join(" ");
  const line = presentAiStatus(view, action, state.hasNewToken);
  // These texts are too long for the row of the switch, so they have a line of their own below it.
  const isNotice =
    line.key === "aiWindow.status.regenerated" ||
    line.key === "aiWindow.status.unreadable";
  const problem = presentAiProblem(view, state, pairing.phase);
  // The text belongs to the error of the status, and another problem can show in its place.
  const detail =
    problem?.key === "aiWindow.error.startFailed" ? status?.detail : undefined;

  // The button that failed can be far below the message in a small window.
  const problemKey = problem?.key;
  useEffect(() => {
    if (problemKey !== undefined) {
      problemRef.current?.scrollIntoView({ block: "nearest" });
    }
  }, [problemKey]);

  const announcement =
    copied !== null
      ? t("common.diagnostic.copied")
      : pairingDone === null
        ? null
        : t(`aiWindow.pairing.done.${pairingDone}`);

  return (
    // `relative` makes the view the containing block of its `sr-only` elements. Without it, such an
    // element is outside the scroll container of the window, and the document can grow.
    // The gaps are smaller while the server runs, because the window then has the most content. The top
    // stays the same, so the switch does not move when the user presses it.
    <main
      className={cn(
        "relative flex w-full flex-col bg-background p-4 text-sm text-foreground select-none",
        isRunning ? "gap-2 pb-3" : "gap-3",
      )}
    >
      {/* All parts align with the first line of the label, so the switch does not move when the label
          wraps in a narrow window. */}
      <div className="flex flex-wrap items-start gap-1.5">
        {/* This box takes the free space, and not the label: a press there must not start the server. */}
        <div className="min-w-0 flex-1">
          <label htmlFor={switchId} className="font-medium">
            {t("aiWindow.enable")}
          </label>
        </div>
        <span
          aria-hidden="true"
          className={cn(
            "mt-1.5 size-2 shrink-0 rounded-full",
            STATUS_DOT_CLASSES[line.tone],
          )}
        />
        {/* One element has the short texts and the notices, so a screen reader speaks each change. */}
        <p
          id={statusId}
          role="status"
          data-tone={line.tone}
          className={cn(
            "text-xs text-muted-foreground",
            isNotice ? "order-last basis-full" : "shrink-0 leading-5 whitespace-nowrap",
          )}
        >
          {t(line.key)}
        </p>
        <Switch
          id={switchId}
          checked={isOn}
          disabled={status === null}
          aria-busy={action === "enabling" || action === "disabling"}
          aria-describedby={isOn ? statusId : `${statusId} ${consentIds}`}
          onCheckedChange={(checked) => {
            void actions.setEnabled(checked);
          }}
          className="mt-px ml-1.5"
        />
      </div>

      {problem !== null ? (
        <Notice ref={problemRef} tone="destructive" role="alert" icon={TriangleAlert}>
          {translate(problem.key, problem.values)}
        </Notice>
      ) : null}
      {detail !== undefined ? (
        <DiagnosticDetails
          summary={t("settings.speech.details.show")}
          openSummary={t("settings.speech.details.hide")}
          text={detail}
        />
      ) : null}

      {isRunning ? null : (
        <p className="text-xs text-muted-foreground">{t("aiWindow.hint")}</p>
      )}
      {status === null ? null : isRunning ? (
        <AiAccessSummary grants={mcpGrantsOf(status)} listId={accessListId} />
      ) : (
        <AiAccessSection
          state={state}
          isLocked={isGrantChoiceLocked(view, state)}
          scopeId={scopeId}
          actions={actions}
        />
      )}
      {isRunning ? (
        <AiPairingSection
          pairing={pairing}
          isLocked={isLocked}
          isPromptCopied={copied === "prompt"}
          accessListId={accessListId}
          actions={actions}
        />
      ) : null}

      <AiManualSection
        url={status?.url ?? null}
        state={state}
        isRunning={status?.running}
        isLocked={isLocked}
        isHttpPreferred={isRunning && pairing.phase === "unavailable"}
        actions={actions}
      />

      <Notice tone="warning" icon={TriangleAlert} className={cn(isRunning && "py-2")}>
        <p id={privacyId}>{t("aiWindow.warning.privacy")}</p>
      </Notice>

      {/* The region exists before its text changes, so a screen reader speaks the change. */}
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {announcement}
      </span>
    </main>
  );
}
