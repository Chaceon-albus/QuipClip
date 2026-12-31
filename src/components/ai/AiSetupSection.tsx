import { useId } from "react";
import { useTranslation } from "react-i18next";
import { TriangleAlert } from "lucide-react";
import { Notice } from "@/components/common/Notice";
import type { AiWindowController, AiWindowState } from "./aiWindowController";
import { presentClientLocation, presentSetupProblem } from "./aiWindowPresenter";
import { ClientSelect, CopyButton, Disclosure, Row } from "./AiWindowParts";

/**
 * The configuration that an AI tool needs one time, so that it can start QuipClip as its bridge
 * (ADR 117). It does not need the server, so the section shows while the server is off too.
 */
export function AiSetupSection({
  state,
  isLocked,
  actions,
}: {
  state: AiWindowState;
  /** Locks the menu of the AI tools, which the direct connection has too. */
  isLocked: boolean;
  actions: Pick<AiWindowController, "copySetup" | "setClient">;
}) {
  const { t } = useTranslation();
  const translate = t as (key: string, options?: Record<string, string>) => string;
  const clientId = useId();
  const locationId = useId();
  const location = presentClientLocation(state.client);
  const problem = presentSetupProblem(state);
  return (
    <Disclosure title={t("aiWindow.setup.title")}>
      <p className="text-muted-foreground">{t("aiWindow.setup.steps")}</p>
      <Row label={t("aiWindow.client")} htmlFor={clientId}>
        <ClientSelect
          id={clientId}
          describedBy={locationId}
          client={state.client}
          isLocked={isLocked}
          onSelect={actions.setClient}
        />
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
      </Row>
      <p id={locationId} className="wrap-break-word text-muted-foreground select-text">
        {translate(location.key, location.values)}
      </p>
      {problem === null ? null : (
        <Notice tone="destructive" role="alert" icon={TriangleAlert}>
          {translate(problem.key, problem.values)}
        </Notice>
      )}
    </Disclosure>
  );
}
