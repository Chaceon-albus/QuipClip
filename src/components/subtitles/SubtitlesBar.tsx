import type { RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { ChevronDown, FileInput, FileOutput } from "lucide-react";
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
import {
  nameParts,
  presentSubtitlesBar,
  type OriginalVideoItems,
  type SubtitlesBarMenu,
} from "./subtitlesBarModel";
import type { SubtitlesWindowController } from "./subtitlesWindowController";

/** The name of a video. The line does not wrap: a long name shortens before its end (`nameParts`). */
function VideoName({ name }: { name: string }) {
  const [start, end] = nameParts(name);
  return (
    <span className="flex min-w-0 whitespace-pre">
      {/* The class `truncate` would show two spaces as one. */}
      <span className="overflow-hidden text-ellipsis">{start}</span>
      {end === "" ? null : <span className="shrink-0">{end}</span>}
    </span>
  );
}

/**
 * The bar above the list, with the buttons Import… and Export (ADR 094, "The bar of the subtitle
 * window"). `presentSubtitlesBar` says what the two buttons do. The bar is there in each phase of the
 * page, also while the page has no list, and it keeps its height.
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
  importRef,
  exportRef,
  onMenuClosed,
}: {
  controller: SubtitlesWindowController;
  files: Pick<SubtitleFilesController, "store">;
  importRef: RefObject<HTMLButtonElement | null>;
  exportRef: RefObject<HTMLButtonElement | null>;
  onMenuClosed: () => void;
}) {
  const { t } = useTranslation();
  const videos = useStore(controller.store, (state) => state.videos);
  const barMenu = useStore(controller.store, (state) => state.barMenu);
  const isRunning = useStore(files.store, (state) => state.isRunning);
  const { canImport, importFrom, canExport, originalVideos } = presentSubtitlesBar(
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

  /** The choice of an item of `menu`. */
  const choose = (menu: SubtitlesBarMenu, action: () => void) => () => {
    controller.chooseFromBarMenu(menu, action);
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
        onSelect={choose("export", () => {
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
        onSelect={choose("export", () => {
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
    <div className="flex h-8 shrink-0 items-center gap-0.5 border-b border-border bg-chrome px-1 select-none">
      {importFrom?.kind === "menu" ? (
        <DropdownMenu {...menuProps("import")}>
          <DropdownMenuTrigger asChild disabled={!canImport}>
            <Button ref={importRef} variant="chrome" size="xs">
              {importLabel}
              <ChevronDown aria-hidden="true" data-icon="inline-end" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent {...contentProps}>
            {importFrom.videos.map((video) => (
              <DropdownMenuItem
                key={video.sourceId}
                aria-label={video.name}
                title={video.name}
                onSelect={choose("import", () => {
                  controller.importFor(video);
                })}
              >
                <VideoName name={video.name} />
              </DropdownMenuItem>
            ))}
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
            if (importFrom !== null) {
              controller.importFor(importFrom.video);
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
            onSelect={choose("export", () => {
              controller.exportAs({ kind: "export", form: "editedVideo" });
            })}
          >
            {t("subtitlesWindow.exportMenu.editedVideo")}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          {originalVideos.map(itemsOf)}
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
