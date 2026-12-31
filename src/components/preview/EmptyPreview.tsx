import { useTranslation } from "react-i18next";
import { Film } from "lucide-react";
import { Button } from "@/components/ui/button";
import { AUDIO_FILE_EXTENSIONS, VIDEO_FILE_EXTENSIONS } from "@/features/media";
import { formatSupportedFormats } from "./previewEmptyState";

// The format names in the empty state come from the list the file dialog filters on, so the
// two cannot disagree.
const SUPPORTED_VIDEO_FORMATS = formatSupportedFormats(VIDEO_FILE_EXTENSIONS);
const SUPPORTED_AUDIO_FORMATS = formatSupportedFormats(AUDIO_FILE_EXTENSIONS);

/**
 * The empty state of the preview: it says what to do, offers the File menu's Open Media action,
 * and names the drop on the window as the other way to open a file. In a low preview, the texts
 * and the button take the place of the icon. The panel scrolls when the preview is too small to
 * hold them (`SCROLL_KEYS_ATTRIBUTE`).
 */
export function EmptyPreview({
  onOpenMedia,
  openMediaKeys,
}: {
  onOpenMedia: () => void;
  /** The `aria-keyshortcuts` value of the Open Media action (ADR 026). */
  openMediaKeys: string | undefined;
}) {
  const { t } = useTranslation();
  return (
    <div
      className="flex max-h-full flex-col items-center gap-3 overflow-y-auto p-4 text-center"
      data-scroll-keys
    >
      <div className="grid size-12 shrink-0 place-items-center rounded-xl border border-preview-border bg-preview-background text-preview-muted [@container(max-height:15rem)]:hidden">
        <Film className="size-6" />
      </div>
      <h2 className="text-sm font-medium text-preview-foreground">
        {t("preview.empty.title")}
      </h2>
      <Button onClick={onOpenMedia} aria-keyshortcuts={openMediaKeys}>
        {t("preview.empty.openVideo")}
      </Button>
      <div className="flex flex-col items-center gap-1 text-xs text-preview-muted">
        <p>{t("preview.empty.dropHint")}</p>
        <p>{SUPPORTED_VIDEO_FORMATS}</p>
        <p>{SUPPORTED_AUDIO_FORMATS}</p>
      </div>
    </div>
  );
}
