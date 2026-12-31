import { useTranslation } from "react-i18next";
import type { AiWindowController, AiWindowState } from "./aiWindowController";
import { ClientRow, CopyButton } from "./AiWindowParts";

/**
 * The configuration that an AI tool needs one time, so that it can start QuipClip as its bridge
 * (ADR 117). It does not need the server, so the copy also works while the server is off. The failure
 * of the copy is in `AiManualSection`.
 */
export function AiSetupSection({
  state,
  isLocked,
  actions,
}: {
  state: AiWindowState;
  /** Locks the menu of the AI tools, which direct HTTP has too. */
  isLocked: boolean;
  actions: Pick<AiWindowController, "copySetup" | "setClient">;
}) {
  const { t } = useTranslation();
  return (
    <>
      <p className="text-muted-foreground">{t("aiWindow.setup.steps")}</p>
      <ClientRow client={state.client} isLocked={isLocked} onSelect={actions.setClient}>
        <CopyButton
          variant="outline"
          size="sm"
          isCopied={state.copied === "setup"}
          isLocked={state.isCopying}
          onClick={() => {
            void actions.copySetup();
          }}
        >
          {t("aiWindow.setup.copy")}
        </CopyButton>
      </ClientRow>
    </>
  );
}
