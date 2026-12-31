import { useEffect, useId, useRef } from "react";
import { useTranslation } from "react-i18next";
import { TriangleAlert } from "lucide-react";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { Notice } from "@/components/common/Notice";
import { Switch } from "@/components/ui/switch";
import type { McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import { MCP_GRANTS, mcpGrantsOf } from "@/features/mcp/types";
import { cn } from "@/lib/utils";
import { AiAccessSection, AiAccessSummary } from "./AiAccessSection";
import { AiHttpSection } from "./AiHttpSection";
import { AiPairingSection } from "./AiPairingSection";
import { AiSetupSection } from "./AiSetupSection";
import {
  isAiCopyLocked,
  isGrantChoiceLocked,
  type AiWindowController,
  type AiWindowState,
} from "./aiWindowController";
import {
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
 * The content of the AI window: the switch with the status, the problem of the last action, the access
 * of the AI tools, the pairing code with the paired clients, and the sections for the setup and for
 * direct HTTP. The code and direct HTTP show only while the server runs. The access is a list while the
 * server runs, and switches while it is off. It shows only with a status: without one, the server can
 * still give an access that the window does not know of.
 *
 * At its initial size (`ai_window.rs`), the window shows all that the user needs before the start with
 * no scrolling, in both languages. Check this again after a change of a text or of the layout.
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
  // choices are there only with the status of a server that is off.
  const chosen =
    status === null || isRunning
      ? []
      : MCP_GRANTS.filter((grant) => state.choices[grant]);
  const consentIds = [
    privacyId,
    ...(chosen.length === 0 ? [] : [scopeId]),
    // A detail does not name its access, so the label comes first.
    ...chosen.flatMap((grant) => [
      grantLabelId(scopeId, grant),
      grantDetailId(scopeId, grant),
    ]),
  ].join(" ");
  const line = presentAiStatus(view, action, state.hasNewToken);
  const problem = presentAiProblem(view, state, pairing.phase);
  // The text belongs to the error of the status. While the server runs, a problem is another one.
  const detail = problem !== null && !isRunning ? status?.detail : undefined;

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
    // `relative` makes the page the containing block of its `sr-only` elements. Without it, such an
    // element is outside the scroll container, and the document can grow.
    <main className="relative flex h-screen w-screen flex-col gap-3 overflow-y-auto bg-background p-4 text-sm text-foreground select-none">
      <div className="space-y-1.5">
        <div className="flex items-center justify-between gap-4">
          <label htmlFor={switchId} className="font-medium">
            {t("aiWindow.enable")}
          </label>
          <Switch
            id={switchId}
            checked={isOn}
            disabled={status === null}
            aria-busy={action === "enabling" || action === "disabling"}
            aria-describedby={isOn ? statusId : `${statusId} ${consentIds}`}
            onCheckedChange={(checked) => {
              void actions.setEnabled(checked);
            }}
          />
        </div>
        <p
          id={statusId}
          role="status"
          data-tone={line.tone}
          className="flex items-center gap-2 text-xs text-muted-foreground"
        >
          <span
            aria-hidden="true"
            className={cn(
              "size-2 shrink-0 rounded-full",
              STATUS_DOT_CLASSES[line.tone],
            )}
          />
          {t(line.key)}
        </p>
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
          choices={state.choices}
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

      <div className="space-y-2">
        <AiSetupSection
          state={state}
          isRunning={isRunning}
          isLocked={isLocked}
          actions={actions}
        />
        {isRunning ? (
          <AiHttpSection
            url={status.url}
            state={state}
            isLocked={isLocked}
            isPreferred={pairing.phase === "unavailable"}
            actions={actions}
          />
        ) : null}
      </div>

      <Notice tone="warning" icon={TriangleAlert}>
        <p id={privacyId}>{t("aiWindow.warning.privacy")}</p>
      </Notice>

      {/* The region exists before its text changes, so a screen reader speaks the change. */}
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {announcement}
      </span>
    </main>
  );
}
