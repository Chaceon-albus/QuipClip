import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { ConfirmDialog } from "@/components/common/ConfirmDialog";
import type { SubtitleVideo } from "@/features/speech/subtitlesWindow";
import type {
  ReplaceSubtitlesQuestion,
  SubtitleFilesController,
} from "./subtitleFilesController";
import { presentReplaceQuestion } from "./subtitleFilesPresenter";
import { useSubtitleFilesText } from "./useSubtitleFilesText";

/**
 * The question before an import replaces the subtitles of a video (ADR 094, "The import"). It names the
 * changes of these subtitles that no file has (ADR 095). `videos` holds the videos of the timeline now.
 *
 * Cancel takes the focus when the dialog opens, so Enter never replaces by accident. When the video
 * got other subtitles before Replace, the question comes again with the new number.
 */
export function ReplaceSubtitlesDialog({
  files,
  videos,
  focusAfterClose,
}: {
  files: SubtitleFilesController;
  videos: readonly SubtitleVideo[];
  /** The element that takes the focus when the dialog closes, or null. */
  focusAfterClose: () => HTMLElement | null;
}) {
  const { t } = useTranslation();
  const textOf = useSubtitleFilesText();
  const question = useStore(files.store, (state) => state.question);

  // Keep the last question while the dialog plays its close animation, so its text does not
  // disappear before the dialog does.
  const [shown, setShown] = useState<ReplaceSubtitlesQuestion | null>(question);
  if (question !== null && question !== shown) {
    setShown(question);
  }

  const text = shown === null ? null : presentReplaceQuestion(shown, videos);

  return (
    <ConfirmDialog
      open={question !== null}
      onOpenChange={(open) => {
        // Radix also closes the dialog after Replace, whose question is not the open one then.
        if (!open && question !== null) {
          files.keep(question);
        }
      }}
      title={t("subtitlesWindow.replace.title")}
      description={
        text === null ? null : (
          // The window can be 240 pixels high. The text then scrolls, and the buttons stay in view.
          <div className="-mr-2 max-h-[calc(100vh-8.5rem)] space-y-2 overflow-y-auto pr-2 wrap-anywhere whitespace-pre-wrap">
            <p>{textOf(text.current)}</p>
            {text.changes !== null && <p>{textOf(text.changes)}</p>}
            <p>{textOf(text.incoming)}</p>
          </div>
        )
      }
      confirmLabel={t("subtitlesWindow.replace.confirm")}
      cancelLabel={t("common.cancel")}
      destructive
      onConfirm={() => {
        if (question !== null) {
          files.replace(question);
        }
      }}
      questionKey={shown}
      confirmFocus={focusAfterClose}
      fallbackFocus={focusAfterClose}
    />
  );
}
