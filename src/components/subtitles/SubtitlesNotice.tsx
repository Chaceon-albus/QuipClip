import { useLayoutEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { CircleCheck, TriangleAlert, X } from "lucide-react";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { Notice } from "@/components/common/Notice";
import { Button } from "@/components/ui/button";
import type { SubtitleFilesNotice } from "./subtitleFilesController";
import { presentSubtitleFilesNotice } from "./subtitleFilesPresenter";
import { useSubtitleFilesText } from "./useSubtitleFilesText";

/**
 * The notice between the bar and the list: how the last import or export ended (ADR 094). It takes one
 * line when its text fits. It takes half of the window at most, and it scrolls then.
 *
 * `onFocusLost` gives the focus to another place when the notice goes away with the focus in it.
 */
export function SubtitlesNotice({
  notice,
  onClose,
  onFocusLost,
}: {
  notice: SubtitleFilesNotice;
  onClose: () => void;
  onFocusLost: () => void;
}) {
  const { t } = useTranslation();
  const textOf = useSubtitleFilesText();
  const { tone, title, texts, path, detail } = presentSubtitleFilesNotice(notice);
  const noticeRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = noticeRef.current;
    return () => {
      if (element?.contains(document.activeElement) === true) {
        onFocusLost();
      }
    };
  }, [onFocusLost]);
  const isFailure = tone === "failure";
  return (
    <div
      ref={noticeRef}
      className="max-h-1/2 shrink-0 overflow-y-auto border-b border-border"
    >
      <Notice
        tone={isFailure ? "destructive" : "success"}
        icon={isFailure ? TriangleAlert : CircleCheck}
        className="rounded-none border-0 px-3 py-1.5"
      >
        <div className="flex items-start gap-2">
          {/* The sentences follow each other on one line while they fit. */}
          <div
            role={isFailure ? "alert" : "status"}
            title={path ?? undefined}
            className="flex min-w-0 flex-1 flex-wrap gap-x-2 gap-y-0.5"
          >
            {title === null ? null : <p className="font-medium">{textOf(title)}</p>}
            {texts.map((text) => (
              <p key={text.key} className="min-w-0 wrap-anywhere whitespace-pre-wrap">
                {textOf(text)}
              </p>
            ))}
          </div>
          <Button
            variant="ghost"
            size="icon-xs"
            className="-my-1 -mr-1.5"
            aria-label={t("subtitlesWindow.notice.dismiss")}
            onClick={onClose}
          >
            <X aria-hidden="true" />
          </Button>
        </div>
      </Notice>
      {detail === null ? null : (
        // The diagnostic stays outside the tinted notice, at full contrast (ADR 011).
        <DiagnosticDetails
          className="px-3 py-1.5"
          summary={t("subtitleSaveError.details.show")}
          openSummary={t("subtitleSaveError.details.hide")}
          text={detail}
        />
      )}
    </div>
  );
}
