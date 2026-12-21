import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { recognitionResultStore } from "@/features/speech/result/store";
import { isMacOS } from "@/lib/platform";
import { useRecognitionRequestNow } from "./recognitionRequestNow";
import { presentSaveSubtitlesMenuItem } from "./subtitleSavePresenter";

export interface SaveSubtitlesMenuItemProps {
  /** Runs the action `saveSubtitles` of the menu. */
  readonly onSelect: () => void;
}

/**
 * The item Save Subtitles… of the File menu of the title bar (ADR 085), on macOS only. It is
 * enabled while the result of the page is current, and it follows the stores that decide that.
 *
 * Render it inside the content of the menu, which Radix mounts only while the menu is open or
 * plays its close animation, so it reads the request of a recognition from the stores only then.
 */
export function SaveSubtitlesMenuItem({ onSelect }: SaveSubtitlesMenuItemProps) {
  const { t } = useTranslation();
  const { scope } = useRecognitionRequestNow();
  const result = useStore(recognitionResultStore, (state) => state.result);
  const item = presentSaveSubtitlesMenuItem(isMacOS(), result, scope);
  if (!item.shown) {
    return null;
  }
  return (
    <DropdownMenuItem disabled={!item.enabled} onClick={onSelect}>
      {t("titleBar.menu.saveSubtitles")}
    </DropdownMenuItem>
  );
}
