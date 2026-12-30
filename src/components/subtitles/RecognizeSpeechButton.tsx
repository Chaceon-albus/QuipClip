import type { ComponentProps, ReactElement, RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { AudioLines, ChevronDown } from "lucide-react";
import { preventFocusOnMouseDown } from "@/components/common/preventFocusOnMouseDown";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { SubtitleFilesController } from "./subtitleFilesController";
import { presentSubtitlesBar, type SubtitlesBarMenu } from "./subtitlesBarModel";
import type { SubtitlesWindowController } from "./subtitlesWindowController";
import { VideoMenuItems } from "./VideoMenuItems";

/**
 * The button Recognize Speech… of the bar and of the guide (ADR 111). It asks the main window for its
 * Recognize Speech dialog, for the one video of the timeline or for the video that the user selects in its
 * menu. `presentSubtitlesBar` says which of the two it does.
 *
 * `menu` names the menu of this button for the controller, because the page takes no key while a menu is
 * open. `onMenuClosed` gives the focus back when the menu closes. A press of the pointer on the button with
 * no menu leaves the focus where it is.
 *
 * With `labelClassName`, the label can be hidden, so the button has a tooltip. The span around the button
 * has it, because a disabled button takes no pointer events.
 */
export function RecognizeSpeechButton({
  controller,
  files,
  menu,
  buttonRef,
  buttonProps,
  labelClassName,
  align,
  onMenuClosed,
}: {
  controller: SubtitlesWindowController;
  files: Pick<SubtitleFilesController, "store">;
  menu: Extract<SubtitlesBarMenu, "recognize" | "guide">;
  buttonRef: RefObject<HTMLButtonElement | null>;
  buttonProps?: Pick<ComponentProps<typeof Button>, "variant" | "size">;
  labelClassName?: string;
  align?: ComponentProps<typeof DropdownMenuContent>["align"];
  onMenuClosed: () => void;
}) {
  const { t } = useTranslation();
  const videos = useStore(controller.store, (state) => state.videos);
  const isOpen = useStore(controller.store, (state) => state.barMenu === menu);
  const isRunning = useStore(files.store, (state) => state.isRunning);
  const { canRecognize, videoChoice } = presentSubtitlesBar(videos, isRunning);
  const text = t("subtitlesWindow.recognize");
  const label = (
    <>
      <AudioLines aria-hidden="true" />
      <span className={labelClassName}>{text}</span>
    </>
  );
  const withTooltip = (button: ReactElement) =>
    labelClassName === undefined ? (
      button
    ) : (
      <span title={text} className="inline-flex">
        {button}
      </span>
    );
  if (videoChoice?.kind !== "menu") {
    return withTooltip(
      <Button
        {...buttonProps}
        ref={buttonRef}
        disabled={!canRecognize}
        onMouseDown={preventFocusOnMouseDown}
        onClick={() => {
          if (videoChoice !== null) {
            controller.recognize(videoChoice.video.sourceId);
          }
        }}
      >
        {label}
      </Button>,
    );
  }
  return withTooltip(
    <DropdownMenu
      open={isOpen}
      onOpenChange={(open) => {
        controller.setBarMenu(menu, open);
      }}
    >
      <DropdownMenuTrigger asChild disabled={!canRecognize}>
        <Button {...buttonProps} ref={buttonRef}>
          {label}
          <ChevronDown aria-hidden="true" data-icon="inline-end" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align={align}
        collisionPadding={8}
        // The menu is as wide as its longest name, up to a limit, and it stays in the window.
        className="w-max max-w-[min(24rem,calc(100vw-1rem))]"
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          onMenuClosed();
        }}
      >
        <VideoMenuItems
          videos={videoChoice.videos}
          isDisabled={(video) => !video.canRecognize}
          onChoose={({ sourceId }) => {
            controller.chooseFromBarMenu(menu, () => {
              controller.recognize(sourceId);
            });
          }}
        />
      </DropdownMenuContent>
    </DropdownMenu>,
  );
}
