import { useTranslation } from "react-i18next";
import { RefreshCw, TriangleAlert } from "lucide-react";
import { Notice } from "@/components/common/Notice";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { AiWindowController, AiWindowState } from "./aiWindowController";
import { ClientRow, CopyButton, Row } from "./AiWindowParts";

/** The dots in the place of the token. Their number says nothing about its length. */
const TOKEN_MASK = "•".repeat(12);

/**
 * The rows of a direct HTTP connection (ADR 115), for an AI tool that does not use the bridge. The
 * page has no token to show, so dots stand in its place. Each start of the server makes a new address
 * and a new token, so there is nothing to copy while the server is off. Without a status, the switch of
 * the server is disabled, so the section does not ask the user to turn it on.
 *
 * Regenerate stays enabled during a copy, so the user can end the access of the old token at once.
 */
export function AiHttpSection({
  url,
  state,
  isRunning,
  isLocked,
  actions,
}: {
  url: string | null;
  state: AiWindowState;
  /** Undefined while the window has no status. */
  isRunning: boolean | undefined;
  isLocked: boolean;
  actions: Pick<AiWindowController, "copy" | "rotateToken" | "setClient">;
}) {
  const { t } = useTranslation();
  const { action, client, copied } = state;
  const hint = <p className="text-muted-foreground">{t("aiWindow.http.hint")}</p>;
  if (!isRunning) {
    return (
      <>
        {hint}
        {isRunning === false ? <p>{t("aiWindow.http.off")}</p> : null}
      </>
    );
  }
  return (
    <>
      {hint}
      {/* The menu comes first, so it stays in its place when the user selects the other way. */}
      <ClientRow client={client} isLocked={isLocked} onSelect={actions.setClient}>
        <CopyButton
          variant="outline"
          size="sm"
          isCopied={copied === "config"}
          isLocked={isLocked}
          onClick={() => {
            void actions.copy("config");
          }}
        >
          {t("aiWindow.copyConfig")}
        </CopyButton>
      </ClientRow>

      <Row label={t("aiWindow.address")}>
        <code className="min-w-0 flex-1 font-mono text-xs wrap-break-word select-text">
          {url}
        </code>
        <CopyButton
          variant="outline"
          size="sm"
          aria-label={t("aiWindow.copyAddress")}
          isCopied={copied === "address"}
          isLocked={isLocked}
          onClick={() => {
            void actions.copy("address");
          }}
        >
          {t("common.diagnostic.copy")}
        </CopyButton>
      </Row>

      <Row label={t("aiWindow.token")}>
        <span className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
          <span aria-hidden="true">{TOKEN_MASK}</span>
          <span className="sr-only">{t("aiWindow.tokenHidden")}</span>
        </span>
        <CopyButton
          variant="outline"
          size="sm"
          aria-label={t("aiWindow.copyToken")}
          isCopied={copied === "token"}
          isLocked={isLocked}
          onClick={() => {
            void actions.copy("token");
          }}
        >
          {t("common.diagnostic.copy")}
        </CopyButton>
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

      <Notice tone="warning" icon={TriangleAlert}>
        {t("aiWindow.warning.token")}
      </Notice>
    </>
  );
}
