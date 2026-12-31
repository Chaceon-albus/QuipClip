import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, TriangleAlert } from "lucide-react";
import { Tabs as TabsPrimitive } from "radix-ui";
import { Notice } from "@/components/common/Notice";
import {
  INITIAL_MANUAL_VIEW,
  settleManualView,
  type ManualMethod,
} from "./aiManualView";
import type { AiWindowController, AiWindowState } from "./aiWindowController";
import { presentSetupProblem } from "./aiWindowPresenter";
import { AiHttpSection } from "./AiHttpSection";
import { AiSetupSection } from "./AiSetupSection";

/**
 * The two ways to connect an AI tool by hand, behind one title that starts closed. The prompt of the
 * pairing is the usual way, so the user needs this section only when they want it, or when no client
 * can pair (`settleManualView`). Only the selected way is in the page.
 */
export function AiManualSection({
  url,
  state,
  isRunning,
  isLocked,
  isHttpPreferred,
  actions,
}: {
  url: string | null;
  state: AiWindowState;
  /** Undefined while the window has no status. */
  isRunning: boolean | undefined;
  isLocked: boolean;
  /** Opens direct HTTP, because no client can pair. */
  isHttpPreferred: boolean;
  actions: Pick<AiWindowController, "copy" | "copySetup" | "rotateToken" | "setClient">;
}) {
  const { t } = useTranslation();
  const translate = t as (key: string, options?: Record<string, string>) => string;
  const [shown, setShown] = useState(INITIAL_MANUAL_VIEW);
  const view = settleManualView(shown, isHttpPreferred);
  if (view !== shown) {
    setShown(view);
  }
  const problem = presentSetupProblem(state);

  return (
    <div className="space-y-2">
      <details
        open={view.isOpen}
        className="group text-xs"
        onToggle={(event) => {
          const isOpen = event.currentTarget.open;
          setShown((current) => ({ ...current, isOpen }));
        }}
      >
        <summary className="flex w-fit list-none items-center gap-1 rounded-sm text-muted-foreground focus-ring outline-none select-none hover:text-foreground [&::-webkit-details-marker]:hidden">
          <ChevronRight
            aria-hidden="true"
            className="size-3.5 transition-transform group-open:rotate-90 motion-reduce:transition-none"
          />
          {t("aiWindow.manual.title")}
        </summary>
        {/* A flex column, because the panel that is hidden takes no gap in it. */}
        <TabsPrimitive.Root
          value={view.method}
          onValueChange={(value) => {
            const method: ManualMethod = value === "http" ? "http" : "stdio";
            setShown((current) => ({ ...current, method }));
          }}
          className="mt-2 flex flex-col gap-2"
        >
          <TabsPrimitive.List
            aria-label={t("aiWindow.manual.method")}
            className="inline-flex h-7 w-fit shrink-0 items-center rounded-lg bg-muted p-[3px]"
          >
            <MethodTab method="stdio">{t("aiWindow.setup.title")}</MethodTab>
            <MethodTab method="http">{t("aiWindow.http.title")}</MethodTab>
          </TabsPrimitive.List>
          <MethodPanel method="stdio">
            <AiSetupSection state={state} isLocked={isLocked} actions={actions} />
          </MethodPanel>
          <MethodPanel method="http">
            <AiHttpSection
              url={url}
              state={state}
              isRunning={isRunning}
              isLocked={isLocked}
              actions={actions}
            />
          </MethodPanel>
        </TabsPrimitive.Root>
      </details>
      {/* The failure is outside the disclosure, so it shows after the user closed the section or selected
          the other way during the copy. */}
      {problem === null ? null : (
        <Notice tone="destructive" role="alert" icon={TriangleAlert}>
          {translate(problem.key, problem.values)}
        </Notice>
      )}
    </div>
  );
}

/** One half of the selector. It has the look of the tabs in Settings, in a smaller size. */
function MethodTab({ method, children }: { method: ManualMethod; children: string }) {
  return (
    <TabsPrimitive.Trigger
      value={method}
      className="inline-flex h-full items-center justify-center rounded-md border border-transparent px-3 text-xs font-medium whitespace-nowrap text-muted-foreground focus-ring transition-colors outline-none hover:text-foreground data-[state=active]:bg-background data-[state=active]:text-foreground data-[state=active]:shadow-sm dark:data-[state=active]:border-input dark:data-[state=active]:bg-input/30"
    >
      {children}
    </TabsPrimitive.Trigger>
  );
}

function MethodPanel({
  method,
  children,
}: {
  method: ManualMethod;
  children: ReactNode;
}) {
  return (
    <TabsPrimitive.Content
      value={method}
      className="space-y-1.5 rounded-sm focus-ring outline-none"
    >
      {children}
    </TabsPrimitive.Content>
  );
}
