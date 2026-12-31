import { useId, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy, RefreshCw, TriangleAlert } from "lucide-react";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { Notice } from "@/components/common/Notice";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { isMcpClientId, MCP_CLIENT_IDS } from "@/features/mcp/clientConfig";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import { cn } from "@/lib/utils";
import {
  isAiCopyLocked,
  type AiWindowController,
  type AiWindowState,
} from "./aiWindowController";
import {
  presentAiProblem,
  presentAiStatus,
  presentClientLocation,
  type AiMessage,
  type AiStatusTone,
} from "./aiWindowPresenter";

const STATUS_DOT_CLASSES: Readonly<Record<AiStatusTone, string>> = {
  off: "bg-muted-foreground",
  on: "bg-success",
  busy: "bg-info motion-safe:animate-pulse",
  error: "bg-destructive",
};

/** The dots in the place of the token. Their number says nothing about its length. */
const TOKEN_MASK = "•".repeat(12);

/** The fade of a locked copy button. It starts late, so a copy that ends at once shows no flicker. */
const COPY_LOCK_CLASSES =
  "aria-disabled:opacity-50 aria-disabled:delay-150 motion-reduce:duration-0";

export interface AiWindowViewProps {
  readonly view: McpStatusView;
  readonly state: AiWindowState;
  readonly actions: Pick<
    AiWindowController,
    "setEnabled" | "rotateToken" | "copy" | "setClient"
  >;
}

/**
 * The content of the AI window: the switch with the status, the problem of the last action, and the
 * rows for an AI tool while the server runs. The page has no token to show, so dots stand in its
 * place.
 *
 * The switch and Regenerate stay enabled while an action runs, because a disabled control loses the
 * keyboard focus. The controller ignores a second press. They also stay enabled during a copy, so the
 * user can end the access at once.
 *
 * The copy buttons and the list of the AI tools are locked during a copy and while the server changes
 * (`isAiCopyLocked`). A copy button then carries `aria-disabled` and not `disabled`, because it has
 * the focus after its own press.
 */
export function AiWindowView({ view, state, actions }: AiWindowViewProps) {
  const { t } = useTranslation();
  const translate = t as (key: string, options?: Record<string, string>) => string;
  const message = ({ key, values }: AiMessage) => translate(key, values);
  const switchId = useId();
  const statusId = useId();
  const privacyId = useId();
  const clientId = useId();
  const locationId = useId();

  const { status } = view;
  const { action, client, copied } = state;
  const isRunning = status?.running === true;
  const isLocked = isAiCopyLocked(view, state);
  const isOn =
    action === "enabling" ? true : action === "disabling" ? false : isRunning;
  const line = presentAiStatus(view, action, state.hasNewToken);
  const problem = presentAiProblem(view, state);
  // The text belongs to the error of the status. While the server runs, a problem is another one.
  const detail = problem !== null && !isRunning ? status?.detail : undefined;

  const copyIcon = (isCopied: boolean) =>
    isCopied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />;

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
            // The privacy text is below the switch, so the focus alone must tell what the user allows.
            aria-describedby={isOn ? statusId : `${statusId} ${privacyId}`}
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
        <Notice tone="destructive" role="alert" icon={TriangleAlert}>
          {message(problem)}
        </Notice>
      ) : null}
      {detail !== undefined ? (
        <DiagnosticDetails
          summary={t("settings.speech.details.show")}
          openSummary={t("settings.speech.details.hide")}
          text={detail}
        />
      ) : null}

      {isRunning ? (
        <div className="space-y-1.5">
          <Row label={t("aiWindow.address")}>
            <code className="min-w-0 flex-1 font-mono text-xs wrap-break-word select-text">
              {status.url}
            </code>
            <Button
              variant="outline"
              size="sm"
              aria-label={t("aiWindow.copyAddress")}
              aria-disabled={isLocked || undefined}
              className={COPY_LOCK_CLASSES}
              onClick={() => {
                void actions.copy("address");
              }}
            >
              {copyIcon(copied === "address")}
              {t("common.diagnostic.copy")}
            </Button>
          </Row>

          <Row label={t("aiWindow.token")}>
            <span className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
              <span aria-hidden="true">{TOKEN_MASK}</span>
              <span className="sr-only">{t("aiWindow.tokenHidden")}</span>
            </span>
            <Button
              variant="outline"
              size="sm"
              aria-label={t("aiWindow.copyToken")}
              aria-disabled={isLocked || undefined}
              className={COPY_LOCK_CLASSES}
              onClick={() => {
                void actions.copy("token");
              }}
            >
              {copyIcon(copied === "token")}
              {t("common.diagnostic.copy")}
            </Button>
            <Button
              variant="outline"
              size="sm"
              aria-label={t("aiWindow.regenerateToken")}
              aria-busy={action === "rotating"}
              onClick={() => {
                void actions.rotateToken();
              }}
            >
              <RefreshCw
                aria-hidden="true"
                className={cn(action === "rotating" && "motion-safe:animate-spin")}
              />
              {t("aiWindow.regenerate")}
            </Button>
          </Row>

          <Row label={t("aiWindow.client")} htmlFor={clientId}>
            <Select
              value={client}
              disabled={isLocked}
              onValueChange={(value) => {
                if (isMcpClientId(value)) {
                  actions.setClient(value);
                }
              }}
            >
              <SelectTrigger
                id={clientId}
                size="sm"
                aria-describedby={locationId}
                className="min-w-max flex-1 transition-[color,background-color,border-color,opacity] disabled:delay-150 motion-reduce:duration-0"
              >
                <SelectValue>{t(`aiWindow.clients.${client}`)}</SelectValue>
              </SelectTrigger>
              <SelectContent position="popper">
                {MCP_CLIENT_IDS.map((id) => (
                  <SelectItem key={id} value={id}>
                    {t(`aiWindow.clients.${id}`)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Button
              size="sm"
              aria-disabled={isLocked || undefined}
              className={COPY_LOCK_CLASSES}
              onClick={() => {
                void actions.copy("config");
              }}
            >
              {copyIcon(copied === "config")}
              {t("aiWindow.copyConfig")}
            </Button>
          </Row>

          <p
            id={locationId}
            className="text-xs wrap-break-word text-muted-foreground select-text"
          >
            {message(presentClientLocation(client))}
          </p>
        </div>
      ) : (
        <p className="text-xs text-muted-foreground">{t("aiWindow.hint")}</p>
      )}

      <Notice tone="warning" icon={TriangleAlert}>
        <div className="space-y-1">
          {isRunning ? <p>{t("aiWindow.warning.token")}</p> : null}
          <p id={privacyId}>{t("aiWindow.warning.privacy")}</p>
        </div>
      </Notice>

      {/* The region exists before its text changes, so a screen reader speaks the change. */}
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {copied === null ? null : t("common.diagnostic.copied")}
      </span>
    </main>
  );
}

/**
 * One row: a label of a fixed width, a value and its buttons. In a window that is narrower than the
 * initial one, the label is above the others. A button that does not fit goes to the next line, so no
 * value is cut.
 */
function Row({
  label,
  htmlFor,
  children,
}: {
  label: string;
  /** The control that the label names, or undefined when the row shows a text. */
  htmlFor?: string;
  children: ReactNode;
}) {
  const className = "w-24 shrink-0 text-xs text-muted-foreground";
  return (
    <div className="flex items-center gap-2 max-[420px]:flex-col max-[420px]:items-stretch max-[420px]:gap-1">
      {htmlFor === undefined ? (
        <span className={className}>{label}</span>
      ) : (
        <label htmlFor={htmlFor} className={className}>
          {label}
        </label>
      )}
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2 max-[420px]:flex-none">
        {children}
      </div>
    </div>
  );
}
