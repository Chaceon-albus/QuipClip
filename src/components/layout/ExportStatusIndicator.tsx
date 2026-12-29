import { useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { FolderOpen, Loader2 } from "lucide-react";
import { ProgressBar } from "@/components/common/ProgressBar";
import { revealLabelKey } from "@/components/export/exportFinishedPresenter";
import { formatRemaining } from "@/components/export/exportProgressPresenter";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import {
  exportPanelStore,
  selectExportOutputAction,
  showExportStoreTarget,
  useExportOutputActionStore,
  useExportPanelStore,
  useExportQueueStore,
  useExportStore,
  type ExportError,
} from "@/features/export";
import { getResolvedLanguage } from "@/i18n";
import { isMacOS } from "@/lib/platform";
import { cn } from "@/lib/utils";
import {
  announcementKeyOf,
  batchInputOf,
  formatIndicatorLine,
  liveStopFailureOf,
  presentExportIndicator,
  presentStopFailureAnnouncement,
  resultLabelKey,
  type ExportBatchSummary,
  type ExportIndicatorView,
  type ExportResultKind,
  type IndicatorTranslate,
} from "./exportIndicatorPresenter";
import { statusBarItem } from "./statusBarItem";
import {
  StatusDismissButton,
  StatusIndicatorFrame,
  StatusIndicatorLine,
  StatusResultButton,
  StatusResultIcon,
} from "./StatusIndicatorFrame";

/**
 * Status bar export progress and result indicator.
 *
 * Subscribes to the export store and panel store directly as a leaf component
 * so high-frequency progress updates do not re-render the status bar.
 * Renders nothing visible when the export dialog is open or when status is idle (ADR 025).
 *
 * Sizing follows the status bar rule: every control is 24px tall, a standalone icon button
 * is a 24px box with a 16px glyph, and an icon inline with text is 14px. The progress item
 * and the result item are `statusBarItem` boxes. The dismiss X and the show-in-folder button
 * of a finished run get the full 24px box but keep the 14px glyph, because they sit next to
 * the result text they act on (`StatusResultButton`).
 *
 * Motion: the indicator enters with a fade and a small rise, and a run that ends gives its result
 * its own entry (`StatusIndicatorFrame`, which also keeps the focus). A finished result also
 * flashes the success tint once. Under `prefers-reduced-motion`, the entry only fades and the
 * flash does not run.
 *
 * A `failed` status that the store still tracks shows as an active item, with the line "Stop
 * failed · export continues". A Stop that fails at the IPC layer gives that state, and the
 * backend still encodes. The item offers no dismiss X, because a reset would drop the only
 * record of the run. The live region announces the failure once, and no result, because the
 * run has not ended.
 *
 * The polite live region is always mounted, because a screen reader announces a change of
 * its content and not a region that appears with its content. It receives the result of a
 * batch that ended while the dialog was hidden, and each failed Stop request that the dialog
 * did not show (`presentStopFailureAnnouncement`). No progress change is announced. It holds
 * text only, no control.
 *
 * The indicator also shows the queue (ADR 049). The active item gives the number of waiting
 * runs. Between two runs of a batch it stays active, so the result of a run in the middle of
 * the batch is not shown or announced. The result of a batch of more than one run adds a
 * summary, and the live region announces the result and the summary once.
 */
export function ExportStatusIndicator() {
  const { t } = useTranslation();
  const panelOpen = useExportPanelStore((state) => state.open);
  const showPanel = useExportPanelStore((state) => state.show);
  // The indicator shows the run of the export store, so the dialog opens on the run view. It
  // never opens on the setup of an export for the queue that the user left (ADR 049). When the
  // export store is idle, the dialog shows its setup step with no open step, and that setup step
  // has the whole export (`showExportStoreTarget`, ADR 067). The open state is read at the call,
  // because Show File calls this after an await.
  const show = () => {
    showExportStoreTarget({ dialogOpen: exportPanelStore.getState().open });
    showPanel();
  };
  const reset = useExportStore((state) => state.reset);
  const runId = useExportStore((state) => state.runId);
  const queue = useExportQueueStore(
    useShallow((state) => ({
      jobs: state.jobs,
      order: state.order,
      waiting: state.waiting,
      removing: state.removing,
      seenEndedCount: state.seenEndedCount,
      submitting: state.submitting,
      ended: state.ended,
    })),
  );
  const dismissEndedBatch = useExportQueueStore((state) => state.dismissEndedBatch);
  // The reset ends the result of the export store. A batch that ended while the export store
  // was idle keeps its rows in the queue, and the second call drops them.
  const dismiss = () => {
    reset();
    dismissEndedBatch();
  };
  const batch = useMemo(() => batchInputOf(queue, { runId }), [queue, runId]);

  const exportData = useExportStore(
    useShallow((state) => ({
      status: state.status,
      audioCheck: state.audioCheck,
      frame: state.frame,
      expectedFrames: state.expectedFrames,
      fps: state.fps,
      speed: state.speed,
      cancelRequested: state.cancelRequested,
      outputPath: state.outputPath,
      tracking: state.tracking,
      encodeStarted: state.encodeStarted,
    })),
  );

  const view = useMemo(
    () =>
      presentExportIndicator({
        ...exportData,
        panelOpen,
        batch,
      }),
    [exportData, panelOpen, batch],
  );

  // The failure of a Stop request while the run continues. It is one error instance for one
  // failure, so a progress event does not change it.
  const stopFailure = useExportStore(liveStopFailureOf);
  // The last failure that the open dialog showed. The dialog announced it, so the region
  // does not announce it again when the dialog hides. The update during render is the React
  // pattern for state that follows other state: React renders again at once.
  const [shownFailure, setShownFailure] = useState<ExportError | null>(null);
  const stopFailureAnnouncement = presentStopFailureAnnouncement({
    failure: stopFailure,
    panelOpen,
    shownFailure,
  });
  if (stopFailureAnnouncement.shownFailure !== shownFailure) {
    setShownFailure(stopFailureAnnouncement.shownFailure);
  }

  const announcementKey = announcementKeyOf(view) ?? stopFailureAnnouncement.key;
  const announcedSummary =
    view !== null && view.kind !== "active" ? view.batchSummary : null;

  return (
    <>
      {/* The result and the summary are two sentences of their own. A space keeps them
          apart, and the region reads them in order as one announcement. */}
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {announcementKey !== null ? t(announcementKey) : ""}
        {announcedSummary !== null && <> {formatBatchSummary(t, announcedSummary)}</>}
      </span>
      <StatusIndicatorFrame viewKind={view?.kind ?? null}>
        {view !== null &&
          (view.kind === "active" ? (
            <ActiveExportItem view={view} onShow={show} />
          ) : (
            <ExportResultItem
              kind={view.kind}
              outputName={view.outputName}
              batchSummary={view.batchSummary}
              lastRunFinished={view.lastRunFinished}
              canDismiss={view.canDismiss}
              runId={runId}
              onShow={show}
              onDismiss={dismiss}
            />
          ))}
      </StatusIndicatorFrame>
    </>
  );
}

type ActiveView = Extract<ExportIndicatorView, { kind: "active" }>;

type Translate = ReturnType<typeof useTranslation>["t"];

/**
 * A view of `t` for the one message of the summary. A call of the full `t` whose result must
 * be a string makes TypeScript resolve the return type over the whole catalog, and that grew
 * too deep for it (TS2589) once the catalog passed about 670 messages.
 */
type BatchSummaryTranslate = (
  key: "statusBar.export.batchSummary",
  values: { count: number; finished: number },
) => string;

/** The text of the summary of a batch, such as "2 of 3 exports finished". */
function formatBatchSummary(t: Translate, summary: ExportBatchSummary): string {
  return (t as BatchSummaryTranslate)("statusBar.export.batchSummary", {
    count: summary.count,
    finished: summary.finished,
  });
}

/**
 * The quieter colour of a secondary status bar text while the window does not have the focus.
 */
const SECONDARY_TEXT_CLASS =
  "whitespace-nowrap text-muted-foreground transition-colors window-inactive:text-muted-foreground-inactive";

/** The progress bar, the percent, and the time estimate of a run behind the editor. */
function ActiveExportItem({ view, onShow }: { view: ActiveView; onShow: () => void }) {
  const { t, i18n } = useTranslation();
  const resolvedLanguage = getResolvedLanguage(i18n);

  const percentFormatter = useMemo(
    () =>
      new Intl.NumberFormat(resolvedLanguage, {
        style: "percent",
        maximumFractionDigits: 0,
      }),
    [resolvedLanguage],
  );

  const frameFormatter = useMemo(
    () => new Intl.NumberFormat(resolvedLanguage),
    [resolvedLanguage],
  );

  const { progress } = view;
  const queuedId = useId();
  // The line keys take plain string values. This view of `t` accepts them without a cast
  // at each call, as in StatusBar.
  const line = formatIndicatorLine(view.line, t as IndicatorTranslate, (fraction) =>
    percentFormatter.format(fraction),
  );

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          onClick={onShow}
          aria-label={line.label}
          aria-describedby={view.queuedCount > 0 ? queuedId : undefined}
          className={cn(statusBarItem({ interactive: true }), "gap-2")}
        >
          <ProgressBar
            size="xs"
            className="w-24 shrink-0"
            value={progress.barValue}
            flowing={progress.phase !== "canceling"}
            aria-hidden
          />
          <StatusIndicatorLine parts={line.parts} slotText={line.slotText} />
          {view.queuedCount > 0 && (
            <span id={queuedId} className={cn(SECONDARY_TEXT_CLASS, "tabular-nums")}>
              {t("statusBar.export.queued", { count: view.queuedCount })}
            </span>
          )}
        </button>
      </TooltipTrigger>
      <TooltipContent className="max-w-md flex-col items-start gap-1 text-xs">
        {view.outputName && (
          <p className="break-all">
            {t("statusBar.export.output", { name: view.outputName })}
          </p>
        )}
        {progress.frame !== null && progress.expectedFrames !== null && (
          <p>
            {t("export.status.frames", {
              frame: frameFormatter.format(progress.frame),
              expectedFrames: frameFormatter.format(progress.expectedFrames),
            })}
          </p>
        )}
        {progress.remainingSeconds !== null && (
          <p>
            {t("statusBar.export.remaining", {
              time: formatRemaining(progress.remainingSeconds),
            })}
          </p>
        )}
        <p>{t("statusBar.export.showHint")}</p>
      </TooltipContent>
    </Tooltip>
  );
}

/** The result of a run that ended behind the editor, with Show and Dismiss (ADR 029). */
function ExportResultItem({
  kind,
  outputName,
  batchSummary,
  lastRunFinished,
  canDismiss,
  runId,
  onShow,
  onDismiss,
}: {
  kind: ExportResultKind;
  outputName: string | null;
  batchSummary: ExportBatchSummary | null;
  lastRunFinished: boolean;
  canDismiss: boolean;
  runId: string | null;
  onShow: () => void;
  onDismiss: () => void;
}) {
  const { t } = useTranslation();
  const revealBusy = useExportOutputActionStore(
    (state) => selectExportOutputAction(state, runId).pending,
  );
  const revealOutput = useExportOutputActionStore((state) => state.reveal);

  const revealLabel = t(revealLabelKey(isMacOS()));
  // The file of the last run, also when a failed run of the batch gives the failed tone.
  const canReveal = lastRunFinished && runId !== null;

  // The status bar has no room for an error message. A failed request opens the dialog,
  // which shows the message inline for this run.
  const handleReveal = async () => {
    if (runId === null) {
      return;
    }
    const outcome = await revealOutput(runId);
    if (outcome === "failed") {
      onShow();
    }
  };

  // The flash is on this group and not on the keyed wrapper around it: both are CSS
  // animations, and one element runs only one `animation` value.
  return (
    <div
      className={cn(
        "flex items-center gap-1 rounded-md",
        kind === "finished" && "animate-success-flash motion-reduce:animate-none",
      )}
    >
      <Tooltip>
        <TooltipTrigger asChild>
          {/* While the window does not have the focus, a status bar label goes one step
              quieter. On the success flash the quieter colour keeps only 3.98:1, so the label
              of a finished export runs a text animation with the flash: it holds the active
              colour while the tint holds, and fades to its own colour while the tint fades
              (globals.css). After the flash the label takes the quieter colour. */}
          <button
            type="button"
            onClick={onShow}
            className={cn(
              statusBarItem({ interactive: true }),
              kind === "finished" &&
                "animate-success-flash-text motion-reduce:animate-none",
            )}
          >
            <StatusResultIcon tone={kind === "canceled" ? "stopped" : kind} />
            {/* The space between the result and the summary is text, so the accessible
                name of the button keeps the two sentences apart. */}
            <span className="whitespace-nowrap">
              {t(resultLabelKey(kind))}
              {batchSummary !== null && (
                <>
                  {" "}
                  <span className={SECONDARY_TEXT_CLASS}>
                    {formatBatchSummary(t, batchSummary)}
                  </span>
                </>
              )}
            </span>
          </button>
        </TooltipTrigger>
        <TooltipContent className="max-w-md flex-col items-start gap-1 text-xs">
          {outputName && (
            <p className="break-all">
              {t("statusBar.export.output", { name: outputName })}
            </p>
          )}
          <p>{t("statusBar.export.showHint")}</p>
        </TooltipContent>
      </Tooltip>
      {canReveal && (
        <StatusResultButton
          label={revealLabel}
          busy={revealBusy}
          onClick={() => void handleReveal()}
        >
          {revealBusy ? (
            <Loader2
              aria-hidden="true"
              className="size-3.5 animate-spin motion-reduce:animate-none"
            />
          ) : (
            <FolderOpen className="size-3.5" />
          )}
        </StatusResultButton>
      )}
      {/* No dismissal while the run is live: the reset would drop the only record of a run
          that the backend still encodes. */}
      {canDismiss && (
        <StatusDismissButton
          label={t("statusBar.export.dismiss")}
          onDismiss={onDismiss}
        />
      )}
    </div>
  );
}
