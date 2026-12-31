import { Trans, useTranslation } from "react-i18next";
import { AlertCircle } from "lucide-react";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { Button } from "@/components/ui/button";
import type { DecodeFailureReason, DecodeFailureView } from "./decodeFailure";

/** The tags of the decode-failure reason messages. `<mono>` wraps a technical value. */
const REASON_COMPONENTS = {
  mono: <span className="font-mono text-preview-foreground" />,
};

/**
 * The reason line of the decode-failure panel.
 *
 * `Trans` types its values from the key. For a union of keys it requires the placeholders of
 * every member, so each case narrows the reason to one placeholder shape and its values.
 */
function DecodeFailureReasonText({ reason }: { reason: DecodeFailureReason }) {
  const { t } = useTranslation();
  switch (reason.shape) {
    case "full":
      return (
        <Trans
          t={t}
          i18nKey={reason.key}
          values={reason.values}
          components={REASON_COMPONENTS}
        />
      );
    case "noProfile":
      return (
        <Trans
          t={t}
          i18nKey={reason.key}
          values={reason.values}
          components={REASON_COMPONENTS}
        />
      );
    case "noPixelFormat":
      return (
        <Trans
          t={t}
          i18nKey={reason.key}
          values={reason.values}
          components={REASON_COMPONENTS}
        />
      );
    case "codecOnly":
      return (
        <Trans
          t={t}
          i18nKey={reason.key}
          values={reason.values}
          components={REASON_COMPONENTS}
        />
      );
    case "container":
      return (
        <Trans
          t={t}
          i18nKey={reason.key}
          values={reason.values}
          components={REASON_COMPONENTS}
        />
      );
    case "plain":
      return t(reason.key);
  }
}

/**
 * The contents of the decode-failure panel: what the system player cannot decode, the step that
 * can make the file play, and the Open Media action for another file. The pane renders the box
 * around them, which scrolls when the preview is too small.
 */
export function DecodeFailureContent({
  failure,
  onOpenMedia,
  openMediaKeys,
}: {
  failure: DecodeFailureView | null;
  onOpenMedia: () => void;
  /** The `aria-keyshortcuts` value of the Open Media action (ADR 026). */
  openMediaKeys: string | undefined;
}) {
  const { t } = useTranslation();
  return (
    <>
      <AlertCircle aria-hidden="true" className="size-6 shrink-0 text-warning" />
      <h2 className="text-sm font-medium text-preview-foreground">
        {t("preview.decodeFailure.title")}
      </h2>
      {failure && (
        <div className="flex w-full flex-col gap-1 text-xs text-preview-muted">
          {/* The values are identifiers a user can copy into a search. */}
          <p className="select-text">
            <DecodeFailureReasonText reason={failure.reason} />
          </p>
          {failure.hintKey !== null && <p>{t(failure.hintKey)}</p>}
          {/* The diagnostic text of a failure of FFmpeg, which is not translated
              (ADR 011). */}
          {failure.detail !== undefined && (
            <DiagnosticDetails
              className="mt-1 w-full text-left"
              summary={t("preview.decodeFailure.details.show")}
              openSummary={t("preview.decodeFailure.details.hide")}
              text={failure.detail}
            />
          )}
        </div>
      )}
      <Button className="mt-1" onClick={onOpenMedia} aria-keyshortcuts={openMediaKeys}>
        {t("preview.decodeFailure.openAnother")}
      </Button>
    </>
  );
}
