import { useEffect, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { Loader2, Settings, TriangleAlert } from "lucide-react";
import { SHORT_STATE_INDICATOR_DELAY_MS } from "@/components/common/delayedIndicator";
import {
  focusTargetAfterRemoval,
  toPromptFocusTarget,
} from "@/components/common/focusTarget";
import { ShortcutTooltipContent } from "@/components/common/ShortcutTooltipContent";
import { useDelayedVisibility } from "@/components/common/useDelayedIndicator";
import { useShortcutLabels } from "@/components/common/useShortcutLabels";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useFfmpegStore } from "@/features/ffmpeg";
import { useAttachedMediaStore } from "@/features/sequence/attachedMedia";
import { recalibratePreview } from "@/features/sequence/playback";
import { findPreviewRegion } from "@/components/preview/previewRegion";
import { usePlaybackStore, type PlaybackStoreState } from "@/features/playback";
import { openSettingsWindow } from "@/features/settings/settingsWindowClient";
import { getResolvedLanguage } from "@/i18n";
import { cn } from "@/lib/utils";
import {
  createFfmpegListFormat,
  presentFfmpegStatus,
  selectFfmpegState,
} from "./ffmpegStatusPresenter";
import { ExportStatusIndicator } from "./ExportStatusIndicator";
import { RecognitionStatusIndicator } from "./RecognitionStatusIndicator";
import {
  presentPlaybackHint,
  selectCalibrationStatus,
  selectCanRecalibrate,
  selectHasReadySource,
  selectIsRecalibrating,
} from "./playbackHintPresenter";
import { presentSourceInfo } from "./sourceInfoPresenter";
import { statusBarItem } from "./statusBarItem";

/** A 16px tall vertical rule between two status bar items, like that of a task indicator. */
const itemSeparatorClass = "h-4 bg-border data-vertical:self-center";

export function StatusBar() {
  const { t, i18n } = useTranslation();
  const media = useAttachedMediaStore((state) => state.media);
  // The key name comes from the binding table (ADR 026).
  const shortcutOf = useShortcutLabels();
  const settingsShortcut = shortcutOf("openSettings");

  const probeStartedRef = useRef(false);
  const ffmpeg = useFfmpegStore(useShallow(selectFfmpegState));
  const startProbe = useFfmpegStore((state) => state.startProbe);

  // Probe ffmpeg readiness once on mount with StrictMode guard
  useEffect(() => {
    if (probeStartedRef.current) {
      return;
    }
    probeStartedRef.current = true;
    void startProbe();
  }, [startProbe]);

  const resolvedLanguage = getResolvedLanguage(i18n);

  const listFormatter = useMemo(
    () => createFfmpegListFormat(resolvedLanguage),
    [resolvedLanguage],
  );

  const numberFormatter = useMemo(
    () =>
      new Intl.NumberFormat(resolvedLanguage, {
        maximumFractionDigits: 3,
      }),
    [resolvedLanguage],
  );

  const statusView = useMemo(
    () =>
      presentFfmpegStatus(ffmpeg, {
        list: listFormatter,
        number: numberFormatter,
      }),
    [ffmpeg, listFormatter, numberFormatter],
  );

  const hasMedia = media !== null;
  // The playback store notifies once per presented frame. One primitive selector per fact,
  // the way TransportBar reads the same store, keeps this footer off that render path without
  // allocating a state object for each notification.
  const hasReadySource = usePlaybackStore((state: PlaybackStoreState) =>
    selectHasReadySource(state, hasMedia),
  );
  const calibrationStatus = usePlaybackStore(selectCalibrationStatus);
  const canRecalibrate = usePlaybackStore(selectCanRecalibrate);
  const isRecalibrating = usePlaybackStore((state: PlaybackStoreState) =>
    selectIsRecalibrating(state, hasMedia),
  );
  const presentedHint = useMemo(
    () =>
      presentPlaybackHint({
        hasReadySource,
        calibrationStatus,
        canRecalibrate,
        isRecalibrating,
      }),
    [hasReadySource, calibrationStatus, canRecalibrate, isRecalibrating],
  );
  // The calibration usually ends at the first presented frame, a few milliseconds after the
  // metadata loads. The neutral Preparing chip therefore shows only after it has lasted
  // SHORT_STATE_INDICATOR_DELAY_MS, like the loading chip of the preview, so an open does not
  // flash it. The warning chip shows at once.
  const isPreparing = presentedHint?.tone === "neutral";
  const showPreparing = useDelayedVisibility(
    isPreparing,
    SHORT_STATE_INDICATOR_DELAY_MS,
  );
  const playbackHint = isPreparing && !showPreparing ? null : presentedHint;

  // The chip starts a recalibration and goes (ADR 063). When it held the focus, the preview
  // section takes it: the section stays for the whole retry, while the items of this bar change
  // with each state (focusTargetAfterRemoval, previewRegion.ts).
  const recalibrateFromChip = (heldFocus: boolean) => {
    recalibratePreview();
    focusTargetAfterRemoval(heldFocus, [
      toPromptFocusTarget(findPreviewRegion()),
    ])?.focus();
  };

  const probe = media ? media.probe : null;
  const sourceInfo = useMemo(
    () => presentSourceInfo(probe, numberFormatter),
    [probe, numberFormatter],
  );

  // The presenters return typed keys with plain string values. This view of `t` accepts
  // them without a cast at each call.
  const translate = t as (
    key: string,
    options?: Readonly<Record<string, string>>,
  ) => string;

  // A missing or failed ffmpeg, or one with no working encoder, cannot export. The item then
  // becomes a warning chip with an icon.
  const ffmpegWarning = statusView.tone === "warning";

  // Layout, from left to right:
  //
  // - Left group: the open source and the playback-position chip. The chip comes right
  //   after the source, because it is the only place that says why Mark In, Mark Out, and
  //   Split are unavailable. The group takes the free width. The source item keeps its full
  //   width, and the chip can shrink: when the group is too narrow, its text ends in an
  //   ellipsis before the group clips anything.
  // - Right group: the application services. FFmpeg, the indicators of the export and of the speech
  //   recognition (ADR 110), and the settings button. The group never shrinks.
  //
  // A vertical separator divides two items. A middle dot only joins two values inside one
  // item, such as `1920 × 1080 · 29.97 fps`.
  //
  // The footer is a size container, so the text of the least important items collapses
  // first when the bar is narrow. The window is never narrower than 1235px (ADR 084), and
  // at that width every item shows its text. Below 56rem (896px), the ready or pending FFmpeg label
  // becomes a status dot. Below 48rem (768px), the playback-position chip and a warning
  // FFmpeg chip keep only their icons. A collapsed label stays in the accessibility tree as
  // `sr-only` text, so the accessible name of each item does not change.
  //
  // The right padding is 8px, not 12px: a 16px glyph centred in the 24px settings button
  // adds a 4px inset, so the glyph sits 12px from the edge. The left group moves 6px to the
  // left, into the 12px left padding, so the text of its first item, inside its own 6px
  // padding, also sits 12px from the edge.
  //
  // While the window does not have the focus, the text and the icons of the bar go one step
  // quieter (`window-inactive:`), as the title bar does. The warning chips keep their colours.
  //
  // The size of the main window at start repeats the height of the bar
  // (`src-tauri/src/main_window.rs`, ADR 081), and `startupWindowSize.test.ts` compares the two.
  return (
    <footer className="@container flex h-7 shrink-0 items-center gap-3 border-t border-border bg-chrome pr-2 pl-3 text-xs text-muted-foreground transition-colors select-none window-inactive:text-muted-foreground-inactive">
      {/* Left: the open source and its playback-position state */}
      <div className="-ml-1.5 flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
        {sourceInfo && (
          <Tooltip>
            <TooltipTrigger asChild>
              {/* Focusable with no role: the item has no action, and a keyboard user must
                  still be able to open its tooltip. */}
              <span tabIndex={0} className={cn(statusBarItem(), "shrink-0")}>
                <span className="min-w-0 truncate">
                  {translate(sourceInfo.lineKey, sourceInfo.lineValues)}
                </span>
              </span>
            </TooltipTrigger>
            <TooltipContent className="max-w-md flex-col items-start gap-1 text-xs">
              {sourceInfo.detail.map((entry) => (
                <p key={entry.key}>{translate(entry.key, entry.values)}</p>
              ))}
            </TooltipContent>
          </Tooltip>
        )}

        {sourceInfo && playbackHint && (
          <Separator orientation="vertical" className={itemSeparatorClass} />
        )}

        {/*
         * Playback-position hint. The timeline playhead carries no visual mark for this
         * state, so this chip is the only place that reports it. The icon and the words
         * carry the state, so colour is not the only cue: a warning triangle for the
         * approximate position, and a spinner in the neutral tone while the calibration
         * runs. The icon stays when the text collapses.
         */}
        {playbackHint && (
          <Tooltip>
            <TooltipTrigger asChild>
              {playbackHint.recalibrates ? (
                // While a new load of the preview can help, the chip is a button that starts it
                // (ADR 063). A click or Enter acts. Space stays the play key of the window,
                // which takes it in the capture phase (ADR 026).
                <button
                  type="button"
                  className={statusBarItem({
                    tone: playbackHint.tone,
                    interactive: true,
                  })}
                  data-tone={playbackHint.tone}
                  onClick={(event) => {
                    recalibrateFromChip(document.activeElement === event.currentTarget);
                  }}
                >
                  <TriangleAlert
                    aria-hidden="true"
                    className="size-3.5 shrink-0 text-warning-text"
                  />
                  <span className="min-w-0 truncate @max-3xl:sr-only">
                    {t(playbackHint.lineKey)}
                  </span>
                </button>
              ) : (
                /* Focusable with no role, for the same reason as the source item. */
                <span
                  tabIndex={0}
                  className={statusBarItem({ tone: playbackHint.tone })}
                  data-tone={playbackHint.tone}
                >
                  {playbackHint.tone === "warning" ? (
                    <TriangleAlert
                      aria-hidden="true"
                      className="size-3.5 shrink-0 text-warning-text"
                    />
                  ) : (
                    <Loader2
                      aria-hidden="true"
                      className="size-3.5 shrink-0 animate-spin motion-reduce:animate-none"
                    />
                  )}
                  <span className="min-w-0 truncate @max-3xl:sr-only">
                    {t(playbackHint.lineKey)}
                  </span>
                </span>
              )}
            </TooltipTrigger>
            <TooltipContent className="max-w-md flex-col items-start gap-1 text-xs">
              {playbackHint.detail.map((key) => (
                <p key={key}>{t(key)}</p>
              ))}
            </TooltipContent>
          </Tooltip>
        )}
      </div>

      {/* Right: FFmpeg, the two task indicators, and the Settings button */}
      <div className="flex shrink-0 items-center">
        {/*
         * The FFmpeg item opens Settings on its FFmpeg tab, which shows the complete status
         * and every detail line. The tooltip keeps a short summary. Its label can shrink:
         * the short version has at most 12 characters, and the label truncates at 12rem.
         */}
        <Tooltip>
          <TooltipTrigger asChild>
            {/* No `aria-haspopup`: Settings is a window of its own, not a popup of this
                page. */}
            <button
              type="button"
              className={statusBarItem({
                tone: ffmpegWarning ? "warning" : "neutral",
                interactive: true,
              })}
              data-tone={statusView.tone}
              onClick={() => {
                void openSettingsWindow("ffmpeg");
              }}
            >
              {ffmpegWarning ? (
                <TriangleAlert
                  aria-hidden="true"
                  className="size-3.5 shrink-0 text-warning-text"
                />
              ) : (
                <span
                  aria-hidden="true"
                  className={cn(
                    "hidden size-2 shrink-0 rounded-full @max-4xl:block",
                    statusView.tone === "ready"
                      ? "bg-success"
                      : "bg-muted-foreground motion-safe:animate-pulse",
                  )}
                />
              )}
              <span
                className={cn(
                  "max-w-48 min-w-0 truncate",
                  ffmpegWarning ? "@max-3xl:sr-only" : "@max-4xl:sr-only",
                )}
              >
                {translate(statusView.labelKey, statusView.labelValues)}
              </span>
            </button>
          </TooltipTrigger>
          <TooltipContent className="max-w-md flex-col items-start gap-1 text-xs">
            {statusView.summary.map((entry) => (
              <p key={entry.id} className="wrap-anywhere">
                {translate(entry.key, entry.values)}
              </p>
            ))}
            <p>{t("statusBar.ffmpeg.settingsHint")}</p>
          </TooltipContent>
        </Tooltip>
        <Separator
          orientation="vertical"
          className={cn("mx-1.5", itemSeparatorClass)}
        />

        <ExportStatusIndicator />
        <RecognitionStatusIndicator />
        {/*
         * Status bar sizing rule: a standalone icon button is a 24px box with a 16px glyph,
         * and an icon inline with text is 14px. The 24px controls fit the 28px bar without
         * making it taller. The chrome variant gives hover the chrome accent in both themes,
         * like the task indicators next to this button, and an inset focus ring, because the
         * bar sits against the window edge.
         *
         * The button opens the Settings window, or brings it forward. The window is not a
         * popup of this page, so the button sets neither `aria-haspopup` nor
         * `aria-expanded`.
         */}
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              variant="chrome"
              size="icon-xs"
              className="window-inactive:text-muted-foreground-inactive"
              aria-label={t("statusBar.settings")}
              aria-keyshortcuts={settingsShortcut?.aria}
              onClick={() => {
                void openSettingsWindow();
              }}
            >
              <Settings className="size-4" strokeWidth={1.75} />
            </Button>
          </TooltipTrigger>
          <ShortcutTooltipContent
            label={t("statusBar.settings")}
            keys={settingsShortcut?.keys}
          />
        </Tooltip>
      </div>
    </footer>
  );
}
