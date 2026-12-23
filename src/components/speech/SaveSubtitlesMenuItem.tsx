import { useTranslation } from "react-i18next";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { isSpeechPlatform } from "@/lib/platform";
import { useSubtitledVideos } from "./saveSubtitlesDialogPage";
import { presentSaveSubtitlesMenuItem } from "./saveSubtitlesPresenter";

export interface SaveSubtitlesMenuItemProps {
  /** Runs the action `saveSubtitles` of the menu. */
  readonly onSelect: () => void;
}

/**
 * The item Save Subtitles… of the File menu of the title bar (ADR 091), on macOS and Windows only
 * (ADR 092). It is enabled while a source of a clip on the timeline has a result with a cue, and
 * it follows the stores that decide that.
 *
 * Render it inside the content of the menu, which Radix mounts only while the menu is open or
 * plays its close animation, so it reads the results only then.
 */
export function SaveSubtitlesMenuItem({ onSelect }: SaveSubtitlesMenuItemProps) {
  const { t } = useTranslation();
  const videos = useSubtitledVideos();
  const item = presentSaveSubtitlesMenuItem(isSpeechPlatform(), videos);
  if (!item.shown) {
    return null;
  }
  return (
    <DropdownMenuItem disabled={!item.enabled} onClick={onSelect}>
      {t("titleBar.menu.saveSubtitles")}
    </DropdownMenuItem>
  );
}
