import { useEffect, useMemo, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { ProgressBar } from "@/components/common/ProgressBar";
import { preventFocusOnMouseDown } from "@/components/common/preventFocusOnMouseDown";
import { Button } from "@/components/ui/button";
import type { SubtitlesRecognition } from "@/features/speech/subtitlesWindow";
import { getResolvedLanguage } from "@/i18n";
import { RecognizeSpeechButton } from "./RecognizeSpeechButton";
import type { SubtitleFilesController } from "./subtitleFilesController";
import { RECOGNITION_STEP_KEYS, type SubtitlesContent } from "./subtitlesContentModel";
import type { SubtitlesWindowController } from "./subtitlesWindowController";
import { VideoName } from "./VideoMenuItems";

/**
 * The guide in the place of an empty list (ADR 111): it says that there is no subtitle, and its button asks
 * for a recognition. `presentSubtitlesContent` gives the sentence, and says whether the button is there.
 */
export function SubtitlesGuide({
  controller,
  files,
  view: { key, offersRecognition },
  buttonRef,
  onMenuClosed,
}: {
  controller: SubtitlesWindowController;
  files: Pick<SubtitleFilesController, "store">;
  view: Extract<SubtitlesContent, { kind: "guide" }>;
  buttonRef: RefObject<HTMLButtonElement | null>;
  onMenuClosed: () => void;
}) {
  const { t } = useTranslation();
  // The guide can go away while its menu is open, for example when a recognition starts. The page takes no
  // key while the controller has an open menu.
  useEffect(
    () => () => {
      controller.setBarMenu("guide", false);
    },
    [controller, offersRecognition],
  );
  return (
    <div className="m-auto flex max-w-80 flex-col items-center gap-4 px-6 py-4 text-center">
      <div className="space-y-1.5">
        <p className="text-sm font-medium">{t("subtitlesWindow.guide.title")}</p>
        {/* Chinese text has no spaces, and a break inside a word is hard to read. So a line breaks after
            punctuation, and inside a word only when the part is wider than the window. */}
        <p className="text-sm text-balance wrap-anywhere break-keep text-muted-foreground">
          {t(key)}
        </p>
      </div>
      {offersRecognition ? (
        <RecognizeSpeechButton
          controller={controller}
          files={files}
          menu="guide"
          buttonRef={buttonRef}
          align="center"
          onMenuClosed={onMenuClosed}
        />
      ) : null}
    </div>
  );
}

/**
 * The recognition that runs, in the place of an empty list (ADR 111). Its button shows the Recognize Speech
 * dialog of the main window, which has Cancel. The title is a live region, so assistive technology reads
 * each step, and not each percent.
 */
export function SubtitlesRecognitionProgress({
  controller,
  files,
  recognition: { name, step, percent },
}: {
  controller: SubtitlesWindowController;
  files: Pick<SubtitleFilesController, "store">;
  recognition: SubtitlesRecognition;
}) {
  const { t, i18n } = useTranslation();
  const isRunning = useStore(files.store, (state) => state.isRunning);
  const language = getResolvedLanguage(i18n);
  const percentFormatter = useMemo(
    () =>
      new Intl.NumberFormat(language, { style: "percent", maximumFractionDigits: 0 }),
    [language],
  );
  return (
    <div className="m-auto flex w-full max-w-72 flex-col items-center gap-4 px-6 py-4 text-center">
      <div className="flex w-full flex-col items-center gap-1">
        <p role="status" className="text-sm font-medium">
          {t(RECOGNITION_STEP_KEYS[step])}
        </p>
        <p
          title={name}
          aria-label={name}
          className="flex max-w-full justify-center text-xs text-muted-foreground"
        >
          <VideoName name={name} />
        </p>
      </div>
      <div className="flex w-full items-center gap-3">
        <ProgressBar
          value={percent}
          size="sm"
          flowing={step !== "canceling"}
          className="flex-1"
          aria-label={t("speechRecognition.progressLabel")}
        />
        {percent === null ? null : (
          <span
            aria-hidden="true"
            className="min-w-8 text-right text-xs text-muted-foreground tabular-nums"
          >
            {percentFormatter.format(percent / 100)}
          </span>
        )}
      </div>
      <Button
        variant="outline"
        size="sm"
        disabled={isRunning}
        onMouseDown={preventFocusOnMouseDown}
        onClick={() => {
          controller.recognize(null);
        }}
      >
        {t("subtitlesWindow.recognition.show")}
      </Button>
    </div>
  );
}
