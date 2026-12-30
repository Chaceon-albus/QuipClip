import type { RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { ChevronDown, FileInput, FileOutput, LocateFixed } from "lucide-react";
import { preventFocusOnMouseDown } from "@/components/common/preventFocusOnMouseDown";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { SubtitleFilesController } from "./subtitleFilesController";
import { RecognizeSpeechButton } from "./RecognizeSpeechButton";
import {
  canGoToCurrentTime,
  presentSubtitlesBar,
  type OriginalVideoItems,
  type SubtitlesBarMenu,
} from "./subtitlesBarModel";
import type { SubtitlesWindowController } from "./subtitlesWindowController";
import { VideoMenuItems, VideoName } from "./VideoMenuItems";

/**
 * The labels of Recognize Speech… and of Go to Current Time in the bar. The window is 400 pixels wide when it
 * opens, and it can be 280 pixels wide. As the bar gets narrower, it first hides the label of Go to
 * Current Time, and then the label of Recognize Speech…. The tooltip and the accessible name keep the text.
 * The Chinese labels are shorter, so they stay in a narrower bar. Each limit is for a bar with the arrows of the
 * menus, which are there with more than one video.
 */
const RECOGNIZE_LABEL =
  "@max-[19rem]:sr-only [:root:not(:lang(zh))_&]:@max-[24rem]:sr-only";
const GO_TO_CURRENT_TIME_LABEL =
  "@max-[24rem]:sr-only [:root:not(:lang(zh))_&]:@max-[31rem]:sr-only";

/**
 * The button Go to Current Time, at the right end of the bar (ADR 091, "The list follows the current
 * subtitle"). It is always there, so nothing in the bar moves. `canGoToCurrentTime` says when it is enabled.
 *
 * A press of the pointer leaves the focus where it is, so the keys still go to the list, and a press on the
 * disabled button does not save an open field. When the button has the focus and becomes disabled, the list
 * takes the focus (`SubtitlesWindow`).
 *
 * The label can be hidden, so the button has a tooltip. The span around the button has the tooltip and takes
 * the press, because a disabled button takes no pointer events.
 */
function GoToCurrentTimeButton({
  controller,
}: {
  controller: SubtitlesWindowController;
}) {
  const { t } = useTranslation();
  const isEnabled = useStore(controller.store, canGoToCurrentTime);
  const text = t("subtitlesWindow.goToCurrentTime");
  return (
    <span
      title={text}
      className="ml-auto inline-flex"
      onMouseDown={preventFocusOnMouseDown}
    >
      <Button
        variant="chrome"
        size="xs"
        disabled={!isEnabled}
        onClick={controller.goToCurrent}
      >
        <LocateFixed aria-hidden="true" />
        <span className={GO_TO_CURRENT_TIME_LABEL}>{text}</span>
      </Button>
    </span>
  );
}

/**
 * The bar above the list, with the buttons Recognize Speech… (ADR 111), Import… and Export (ADR 094, "The
 * bar of the subtitle window"), and with Go to Current Time at its right end. `presentSubtitlesBar` says what
 * the first three do. The bar is there in each phase of the page, also while the page has no list, and it
 * keeps its height.
 *
 * The controller of the page holds the open menu, because the page takes no key while a menu is open. It
 * also starts each task, because a task waits for the edit before it (ADR 095, "The order"). `files` only
 * says whether a task runs.
 *
 * `onMenuClosed` gives the focus back when a menu closes. A press of the pointer on Import… with no
 * menu leaves the focus where it is, so the keys still go to the list.
 */
export function SubtitlesBar({
  controller,
  files,
  recognizeRef,
  importRef,
  exportRef,
  onMenuClosed,
}: {
  controller: SubtitlesWindowController;
  files: Pick<SubtitleFilesController, "store">;
  recognizeRef: RefObject<HTMLButtonElement | null>;
  importRef: RefObject<HTMLButtonElement | null>;
  exportRef: RefObject<HTMLButtonElement | null>;
  onMenuClosed: () => void;
}) {
  const { t } = useTranslation();
  const videos = useStore(controller.store, (state) => state.videos);
  const barMenu = useStore(controller.store, (state) => state.barMenu);
  const isRunning = useStore(files.store, (state) => state.isRunning);
  const { canImport, videoChoice, canExport, originalVideos } = presentSubtitlesBar(
    videos,
    isRunning,
  );

  const menuProps = (menu: SubtitlesBarMenu) => ({
    open: barMenu === menu,
    onOpenChange: (open: boolean) => {
      controller.setBarMenu(menu, open);
    },
  });
  const contentProps = {
    collisionPadding: 8,
    // The menu is as wide as its longest name, up to a limit, and it stays in the window.
    className: "w-max max-w-[min(24rem,calc(100vw-1rem))]",
    onCloseAutoFocus: (event: Event) => {
      event.preventDefault();
      onMenuClosed();
    },
  };

  /** The choice of an item of the menu of Export. */
  const chooseExport = (action: () => void) => () => {
    controller.chooseFromBarMenu("export", action);
  };

  const importLabel = (
    <>
      <FileInput aria-hidden="true" />
      {t("subtitlesWindow.import")}
    </>
  );

  const itemsOf = ({ sourceId, name }: OriginalVideoItems) => (
    <DropdownMenuGroup key={sourceId} aria-label={name ?? undefined}>
      {name === null ? null : (
        // The group has the name for assistive technology.
        <DropdownMenuLabel aria-hidden="true" title={name} className="pt-2">
          <VideoName name={name} />
        </DropdownMenuLabel>
      )}
      <DropdownMenuItem
        onSelect={chooseExport(() => {
          controller.exportAs({
            kind: "export",
            form: "originalVideo",
            sourceId,
            format: "srt",
          });
        })}
      >
        {t("subtitlesWindow.exportMenu.originalVideoSrt")}
      </DropdownMenuItem>
      <DropdownMenuItem
        onSelect={chooseExport(() => {
          controller.exportAs({
            kind: "export",
            form: "originalVideo",
            sourceId,
            format: "json",
          });
        })}
      >
        {t("subtitlesWindow.exportMenu.originalVideoJson")}
      </DropdownMenuItem>
    </DropdownMenuGroup>
  );

  return (
    <div className="@container flex h-8 shrink-0 items-center gap-0.5 border-b border-border bg-chrome px-1 select-none">
      <RecognizeSpeechButton
        controller={controller}
        files={files}
        menu="recognize"
        buttonRef={recognizeRef}
        buttonProps={{ variant: "chrome", size: "xs" }}
        labelClassName={RECOGNIZE_LABEL}
        onMenuClosed={onMenuClosed}
      />
      {videoChoice?.kind === "menu" ? (
        <DropdownMenu {...menuProps("import")}>
          <DropdownMenuTrigger asChild disabled={!canImport}>
            <Button ref={importRef} variant="chrome" size="xs">
              {importLabel}
              <ChevronDown aria-hidden="true" data-icon="inline-end" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent {...contentProps}>
            <VideoMenuItems
              videos={videoChoice.videos}
              onChoose={(video) => {
                controller.chooseFromBarMenu("import", () => {
                  controller.importFor(video);
                });
              }}
            />
          </DropdownMenuContent>
        </DropdownMenu>
      ) : (
        <Button
          ref={importRef}
          variant="chrome"
          size="xs"
          disabled={!canImport}
          onMouseDown={preventFocusOnMouseDown}
          onClick={() => {
            if (videoChoice !== null) {
              controller.importFor(videoChoice.video);
            }
          }}
        >
          {importLabel}
        </Button>
      )}
      <DropdownMenu {...menuProps("export")}>
        <DropdownMenuTrigger asChild disabled={!canExport}>
          <Button ref={exportRef} variant="chrome" size="xs">
            <FileOutput aria-hidden="true" />
            {t("subtitlesWindow.export")}
            <ChevronDown aria-hidden="true" data-icon="inline-end" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent {...contentProps}>
          <DropdownMenuItem
            onSelect={chooseExport(() => {
              controller.exportAs({ kind: "export", form: "editedVideo" });
            })}
          >
            {t("subtitlesWindow.exportMenu.editedVideo")}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          {originalVideos.map(itemsOf)}
        </DropdownMenuContent>
      </DropdownMenu>
      <GoToCurrentTimeButton controller={controller} />
    </div>
  );
}
