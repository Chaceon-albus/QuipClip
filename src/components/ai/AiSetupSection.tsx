import { useId } from "react";
import { useTranslation } from "react-i18next";
import { TriangleAlert } from "lucide-react";
import { Notice } from "@/components/common/Notice";
import type { AiWindowController, AiWindowState } from "./aiWindowController";
import { presentClientLocation, presentSetupProblem } from "./aiWindowPresenter";
import { ClientSelect, CopyButton, Disclosure, Row } from "./AiWindowParts";

/**
 * The configuration that an AI tool needs one time, so that it can start QuipClip as its bridge
 * (ADR 117). It does not need the server, so the section shows while the server is off too. It is in
 * full view then. While the server runs, it is behind its title, so the pairing code has the space.
 */
export function AiSetupSection({
  state,
  isRunning,
  isLocked,
  actions,
}: {
  state: AiWindowState;
  /** Puts the section behind its title. */
  isRunning: boolean;
  /** Locks the menu of the AI tools, which the direct connection has too. */
  isLocked: boolean;
  actions: Pick<AiWindowController, "copySetup" | "setClient">;
}) {
  const { t } = useTranslation();
  const translate = t as (key: string, options?: Record<string, string>) => string;
  const titleId = useId();
  const clientId = useId();
  const locationId = useId();
  const location = presentClientLocation(state.client);
  const problem = presentSetupProblem(state);
  const title = t("aiWindow.setup.title");
  const content = (
    <>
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
    </>
  );
  const alert =
    problem === null ? null : (
      <Notice tone="destructive" role="alert" icon={TriangleAlert}>
        {translate(problem.key, problem.values)}
      </Notice>
    );
  if (isRunning) {
    // The failure is outside the disclosure, so it shows while the section is closed. A copy from before
    // the start can fail after it. The failure must not set `open`: its end would close the section
    // during the next try.
    return (
      <>
        <Disclosure title={title}>{content}</Disclosure>
        {alert}
      </>
    );
  }
  return (
    <section aria-labelledby={titleId} className="space-y-1.5 text-xs">
      <h2 id={titleId} className="text-sm font-medium">
        {title}
      </h2>
      {content}
      {alert}
    </section>
  );
}
