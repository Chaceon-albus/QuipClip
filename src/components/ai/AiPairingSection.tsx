import { useId, useLayoutEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { RefreshCw, TriangleAlert, Unplug } from "lucide-react";
import { Notice } from "@/components/common/Notice";
import { formatAutosaveTime } from "@/components/layout/autosaveTime";
import type { McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpConnection } from "@/features/mcp/types";
import { cn } from "@/lib/utils";
import type { AiWindowController } from "./aiWindowController";
import {
  formatConnectionPrompt,
  presentCodeLine,
  presentDisconnectProblem,
  shortConnectionId,
} from "./aiWindowPresenter";
import { CopyButton, LockableButton } from "./AiWindowParts";

/** Stands in the place of the code while there is none, so the window does not jump. */
const CODE_MASK = "QC-••••-••••-••••";

export interface AiPairingSectionProps {
  readonly pairing: McpPairingState;
  readonly isLocked: boolean;
  readonly isPromptCopied: boolean;
  /** The id of the list of the access that the code gives. The rules refer to it. */
  readonly accessListId: string;
  readonly actions: Pick<
    AiWindowController,
    "copyPrompt" | "refreshCode" | "disconnect"
  >;
}

/**
 * The pairing code with the button that copies the prompt, and the clients that used a code (ADR 117).
 *
 * The time of the code changes each second, so it is not in a live region.
 */
export function AiPairingSection({
  pairing,
  isLocked,
  isPromptCopied,
  accessListId,
  actions,
}: AiPairingSectionProps) {
  const { t, i18n } = useTranslation();
  const translate = t as (key: string, options?: Record<string, string>) => string;
  const codeLabelId = useId();
  const rulesId = useId();
  const { phase, code, isRefreshing } = pairing;

  if (phase === "unavailable") {
    return (
      <>
        <Notice icon={Unplug}>
          <p>{t("aiWindow.pairing.unavailable")}</p>
        </Notice>
        {/* There is no list now, so no row can show these. */}
        {pairing.failedDisconnects.map((id) => (
          <DisconnectProblem key={id} id={id} />
        ))}
      </>
    );
  }

  const line = presentCodeLine(pairing);
  const codeClassName = "font-mono text-xl font-bold tracking-wide whitespace-nowrap";
  return (
    <>
      <section
        aria-labelledby={codeLabelId}
        className="flex flex-col gap-1.5 rounded-lg border border-border bg-card px-3 py-2.5 text-xs text-muted-foreground"
      >
        {/* The button is at the end, so a change of the text before it does not move it. In a narrow
            window, the title always has its own line, because only some of the texts fit beside it. */}
        <div className="flex flex-wrap items-center gap-x-2">
          <h2
            id={codeLabelId}
            className="mr-auto font-medium text-foreground max-[420px]:basis-full"
          >
            {t("aiWindow.pairing.title")}
          </h2>
          <span className="tabular-nums max-[420px]:mr-auto">
            {translate(line.key, line.values)}
          </span>
          <LockableButton
            variant="ghost"
            size="xs"
            // The label of the button, and not its hover fill, ends at the edge of the copy button.
            className="-mr-2"
            isLocked={isLocked}
            aria-busy={isRefreshing}
            onClick={() => {
              void actions.refreshCode();
            }}
          >
            <RefreshCw
              aria-hidden="true"
              className={cn(isRefreshing && "motion-safe:animate-spin")}
            />
            {t("aiWindow.pairing.refresh")}
          </LockableButton>
        </div>
        <div className="flex items-center justify-between gap-x-3 gap-y-1.5 max-[500px]:flex-col max-[500px]:items-stretch">
          {code === null ? (
            <span aria-hidden="true" className={cn(codeClassName, "opacity-50")}>
              {CODE_MASK}
            </span>
          ) : (
            <code className={cn(codeClassName, "text-foreground select-all")}>
              {code}
            </code>
          )}
          <CopyButton
            isCopied={isPromptCopied}
            isLocked={isLocked}
            // The rules say "shown above", so the focus alone must also tell the access.
            aria-describedby={`${accessListId} ${rulesId}`}
            onClick={() => {
              void actions.copyPrompt((newCode, grants, command) =>
                formatConnectionPrompt(
                  translate,
                  i18n.resolvedLanguage,
                  newCode,
                  grants,
                  command,
                ),
              );
            }}
          >
            {t("aiWindow.pairing.copyPrompt")}
          </CopyButton>
        </div>
        <p id={rulesId}>{t("aiWindow.pairing.rules")}</p>
      </section>
      {phase === "ready" ? (
        <Connections pairing={pairing} onDisconnect={actions.disconnect} />
      ) : null}
    </>
  );
}

/** Tells that the client with `id` can still have its access. */
function DisconnectProblem({ id }: { id: string }) {
  const { t } = useTranslation();
  const translate = t as (key: string, options?: Record<string, string>) => string;
  const { key, values } = presentDisconnectProblem(id);
  return (
    <Notice tone="destructive" role="alert" icon={TriangleAlert}>
      {translate(key, values)}
    </Notice>
  );
}

function Connections({
  pairing: { connections, disconnecting, failedDisconnects },
  onDisconnect,
}: {
  pairing: Pick<McpPairingState, "connections" | "disconnecting" | "failedDisconnects">;
  onDisconnect: (id: string) => Promise<void>;
}) {
  const { t } = useTranslation();
  const labelId = useId();
  const isEmpty = connections.length === 0;
  return (
    <section
      // A row that goes away gives its focus to this section.
      tabIndex={-1}
      aria-labelledby={labelId}
      className="text-xs text-muted-foreground outline-none"
    >
      <h2 id={labelId}>
        {isEmpty ? t("aiWindow.connections.none") : t("aiWindow.connections.title")}
      </h2>
      {isEmpty ? null : (
        <>
          <ul className="my-1 space-y-1">
            {connections.map((connection) => (
              <Connection
                key={connection.id}
                connection={connection}
                isDisconnecting={disconnecting.includes(connection.id)}
                hasFailed={failedDisconnects.includes(connection.id)}
                onDisconnect={() => {
                  void onDisconnect(connection.id);
                }}
              />
            ))}
          </ul>
          <p>{t("aiWindow.connections.unverified")}</p>
        </>
      )}
    </section>
  );
}

/**
 * One client, until Rust confirms its end. Its name comes from the client itself, so `bdi` keeps the
 * direction of the name away from the other texts, and no message contains it. The end of the id comes
 * from QuipClip. It has a line of its own in another style, so a name cannot take its place.
 */
function Connection({
  connection: { id, client, connectedAtMs },
  isDisconnecting,
  hasFailed,
  onDisconnect,
}: {
  connection: McpConnection;
  isDisconnecting: boolean;
  hasFailed: boolean;
  onDisconnect: () => void;
}) {
  const { t, i18n } = useTranslation();
  const rowRef = useRef<HTMLLIElement>(null);
  const nameId = useId();
  const shortId = useId();
  const accessId = useId();
  const buttonId = useId();

  // The row can go away while its button has the focus, and the focus must stay near it. The row is
  // still in the page when this cleanup runs.
  useLayoutEffect(() => {
    const row = rowRef.current;
    return () => {
      if (row?.contains(document.activeElement)) {
        row.closest("section")?.focus();
      }
    };
  }, []);

  // The failure makes the row taller, and its new part can be below the end of a small window.
  useLayoutEffect(() => {
    if (hasFailed) {
      rowRef.current?.scrollIntoView({ block: "nearest" });
    }
  }, [hasFailed]);

  return (
    <li ref={rowRef} className="flex flex-wrap items-center gap-2">
      <div className="min-w-0 flex-1">
        <bdi
          id={nameId}
          className="block text-sm wrap-anywhere text-foreground select-text"
        >
          {client === "" ? t("aiWindow.connections.unnamed") : client}
        </bdi>
        <span id={shortId} className="block font-mono select-text">
          {t("aiWindow.connections.id", { id: shortConnectionId(id) })}
        </span>
        <span id={accessId} className="block">
          {t("aiWindow.connections.access", {
            time: formatAutosaveTime(connectedAtMs, i18n.resolvedLanguage),
          })}
        </span>
      </div>
      <LockableButton
        id={buttonId}
        variant="outline"
        size="xs"
        isLocked={isDisconnecting}
        aria-busy={isDisconnecting}
        aria-labelledby={`${buttonId} ${nameId}`}
        // The id comes first, because two clients can have the same name and the same time.
        aria-describedby={`${shortId} ${accessId}`}
        onClick={onDisconnect}
      >
        {isDisconnecting
          ? t("aiWindow.connections.disconnecting")
          : t("aiWindow.connections.disconnect")}
      </LockableButton>
      {hasFailed ? (
        <div className="basis-full">
          <DisconnectProblem id={id} />
        </div>
      ) : null}
    </li>
  );
}
