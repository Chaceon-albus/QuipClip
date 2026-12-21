import {
  useCallback,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type MouseEvent,
} from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useStore } from "zustand";
import { ChevronDown, FileOutput, Loader2 } from "lucide-react";
import appIcon from "@/assets/brand/app-icon.svg";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Separator } from "@/components/ui/separator";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { ShortcutTooltipContent } from "@/components/common/ShortcutTooltipContent";
import { useOpenMediaAction } from "@/components/common/useOpenMediaAction";
import { useShortcutLabels } from "@/components/common/useShortcutLabels";
import { ExportDialog } from "@/components/export/ExportDialog";
import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import { useExportPanelStore, useExportStore } from "@/features/export";
import { useProjectTitle, type ProjectTitle } from "@/features/project/projectTitle";
import { useProjectSaveErrorStore } from "@/features/project/saveErrorStore";
import { useAttachedMediaStore } from "@/features/sequence/attachedMedia";
import { useSequenceMediaStore } from "@/features/sequence/media";
import { resolveTimecodeDisplay } from "@/features/playback";
import { useTimecodePreference } from "@/features/settings/timecodePreference";
import {
  selectExportSegmentCount,
  totalExportSegments,
  useTimelineStore,
  type TimelineStoreState,
} from "@/features/timeline";
import { splitFileName } from "@/lib/fileName";
import { isMacOS } from "@/lib/platform";
import { TITLE_BAR_FILE_MENU_MARKER, TITLE_BAR_MARKER } from "@/lib/titleBar";
import { cn } from "@/lib/utils";
import {
  isRecognizeSpeechDialogOpen,
  recognizeSpeechDialogStore,
} from "@/components/speech/recognizeSpeechDialogController";
import { presentRecognizeSpeechMenuItem } from "@/components/speech/recognizeSpeechPresenter";
import { SaveSubtitlesMenuItem } from "@/components/speech/SaveSubtitlesMenuItem";
import {
  isSubtitleSaveErrorOpen,
  subtitleSaveStore,
} from "@/components/speech/subtitleSaveController";
import { canExportMedia } from "./actionConditions";
import {
  autosavesDialogStore,
  isAutosavesDialogOpen,
} from "./autosavesDialogController";
import { presentExportAction, type ExportActionLabel } from "./exportActionPresenter";
import { openExportFlow } from "./exportFlowController";
import { quitGuard } from "./quitGuardController";
import { matchPrompt } from "./matchPromptController";
import type { ShortcutAction } from "./shortcutBindings";
import {
  isMenuItemAvailable,
  planMenuItemCommand,
  type ShortcutSnapshot,
} from "./shortcutCommands";
import { resolveTitleBarPadding } from "./titleBarLayout";
import { keepsFocusOnPress, presentTitleBarModal } from "./titleBarModal";
import { readShortcutSnapshot, runShortcutCommand } from "./useKeyboardShortcuts";
import { useWindowState } from "./useWindowState";
import { CloseGlyph, MaximizeGlyph, MinimizeGlyph, RestoreGlyph } from "./WindowGlyphs";
import { resolveMaximizeControl } from "./windowStateSync";

/**
 * The hover delay of the full path. It is longer than the default of the shell, because the
 * title is not a control and a pointer often crosses it on the way to the window edge.
 */
const PATH_TOOLTIP_DELAY_MS = 600;

/** The gap between the title and its path tooltip, in pixels. */
const PATH_TOOLTIP_OFFSET = 6;

/**
 * The title text while the window does not have the focus. The system dims the title of an
 * inactive window, on Windows and on macOS, and these classes mirror that: each text colour
 * goes one step quieter (`--chrome-foreground-inactive` and `--muted-foreground-inactive` in
 * globals.css), and still keeps 4.5:1 on the chrome. An opacity cannot do this: at 75 % the
 * muted title text keeps only 3.23:1 on the light chrome. The colour fades at the speed of a
 * hover.
 */
const INACTIVE_TITLE_TEXT_CLASS =
  "transition-colors window-inactive:text-chrome-foreground-inactive";
const INACTIVE_MUTED_TEXT_CLASS =
  "transition-colors window-inactive:text-muted-foreground-inactive";

/**
 * A Windows window button. The size is the Windows 11 caption button: 46 pixels wide, and the
 * full height of the title bar above its bottom border.
 *
 * That height is 39 pixels, and a centred 10 pixel glyph would start 14.5 pixels down. The
 * anti-aliased close glyph would then straddle two pixel rows. The 1 pixel bottom padding
 * makes the content box 38 pixels, so the glyph starts on a whole pixel, 14 pixels down.
 *
 * The focus ring is inset (`focus-ring-inset`), so the edge of the window does not clip it.
 * The ring is an outline, so forced-colors mode draws it as a visible focus mark.
 */
const WINDOW_BUTTON_CLASS =
  "group/window-button inline-flex w-[46px] items-center justify-center pb-px text-chrome-foreground transition-colors focus-ring-inset";

/** The hover and press fills of the minimize and maximize buttons. */
const WINDOW_BUTTON_FILL_CLASS =
  "hover:bg-foreground/[0.06] active:bg-foreground/[0.12]";

/**
 * The hover and press fills of the close button. The red is the fixed Windows 11 close colour.
 * The system uses it in the light theme and in the dark theme, so no palette token replaces it.
 *
 * On the red fill the focus ring is white, like the glyph: --ring keeps only 1.22:1 (light)
 * and 2.37:1 (dark) against that red, and white keeps 5.66:1. The ring utility sets its colour
 * at rest, so these state classes replace it.
 */
const CLOSE_BUTTON_FILL_CLASS =
  "hover:bg-[#c42b1c] hover:text-white hover:outline-white active:bg-[#c42b1c]/90 active:text-white active:outline-white";

/**
 * The glyph of a window button. While the window does not have the focus, the glyph dims, as
 * the system glyphs do: at 60 % it keeps 3.89:1 (light) and 5.40:1 (dark) on the chrome, above
 * the 3:1 of an icon. Hover and press show it at full strength again, so the white glyph on the
 * close colour does not dim. The dim is on the glyph only, so the fills keep their colour.
 *
 * The `window-inactive:` variant adds no specificity, so the plain `group-hover` and
 * `group-active` rules win over the dim in any order.
 */
const WINDOW_GLYPH_CLASS =
  "transition-opacity window-inactive:opacity-60 group-hover/window-button:opacity-100 group-active/window-button:opacity-100";

export function TitleBar() {
  const { t } = useTranslation();
  // Everything that is not macOS takes the Windows branch, so Linux gets the
  // Windows title bar.
  const isMac = isMacOS();
  const media = useAttachedMediaStore((state) => state.media);
  const segmentCount = useTimelineStore(selectExportSegmentCount);
  const exportStatus = useExportStore((state) => state.status);
  const exportTracking = useExportStore((state) => state.tracking);
  const exportDialogOpen = useExportPanelStore((state) => state.open);
  const setExportDialogOpen = useExportPanelStore((state) => state.setOpen);
  const quitPromptOpen = useStore(quitGuard.store, (state) => state.prompt !== null);
  const saveErrorOpen = useProjectSaveErrorStore((state) => state.error !== null);
  const projectOpenOpen = useStore(
    quitGuard.openStep.store,
    (state) => state.phase.kind !== "idle",
  );
  const matchPromptOpen = useStore(
    matchPrompt.store,
    (state) => state.entries !== null,
  );
  const autosavesOpen = useStore(autosavesDialogStore, isAutosavesDialogOpen);
  const recognizeSpeechOpen = useStore(
    recognizeSpeechDialogStore,
    isRecognizeSpeechDialogOpen,
  );
  const subtitleSaveErrorOpen = useStore(subtitleSaveStore, isSubtitleSaveErrorOpen);
  // While a dialog of this window is open, the bar takes the pointer for the window drag and
  // the window buttons, and the File menu and Export do not (`titleBarModal.ts`).
  const modal = presentTitleBarModal({
    exportDialogOpen,
    quitPromptOpen,
    saveErrorOpen,
    projectOpenOpen,
    matchPromptOpen,
    autosavesOpen,
    recognizeSpeechOpen,
    subtitleSaveErrorOpen,
  });
  // The key names come from the binding table (ADR 026). Save As has no key (ADR 072).
  const shortcutOf = useShortcutLabels();
  const openMediaShortcut = shortcutOf("openMedia");
  const saveShortcut = shortcutOf("saveProject");
  const exportShortcut = shortcutOf("export");
  // Save and Save As run under the conditions of their keys (ADR 072): a clip on the sequence,
  // no trim that drags and no armed edge press (`isMenuItemAvailable`). The bar follows each of
  // those facts, so the disabled state of the items changes while the menu is open. The other
  // facts of the snapshot are read when the bar renders.
  const clips = useTimelineStore((state) => state.clips);
  const isTrimDragging = useSyncExternalStore(
    segmentTrimSession.subscribe,
    segmentTrimSession.isDragging,
  );
  const isTrimArmed = useSyncExternalStore(
    segmentTrimSession.subscribe,
    segmentTrimSession.isPressArmed,
  );
  const menuSnapshot = (): ShortcutSnapshot => {
    const snapshot = readShortcutSnapshot();
    return {
      ...snapshot,
      timeline: { ...snapshot.timeline, clips },
      isTrimDragging,
      isTrimArmed,
    };
  };
  const canSave = isMenuItemAvailable("saveProject", menuSnapshot());
  const canSaveAs = isMenuItemAvailable("saveProjectAs", menuSnapshot());
  // Recognize Speech has the condition of Export, open media, and only macOS has it (ADR 085).
  const recognizeSpeechItem = presentRecognizeSpeechMenuItem(
    isMac,
    canExportMedia(media !== null),
  );
  // The name of the project file and its mark for changes that are not saved (ADR 072).
  const projectTitle = useProjectTitle();

  // The duration in the tooltip uses the timecode format of the open source (ADR 028).
  const timecodePreference = useTimecodePreference((state) => state.format);
  // The total of the segments is on the axis of the sequence (ADR 052), so it reads the probe of
  // the sequence, which is the probe of the one clip when there is one clip.
  const probe = useSequenceMediaStore((state) => state.media?.probe);
  const timecodeDisplay = useMemo(
    () => resolveTimecodeDisplay(timecodePreference, probe),
    [timecodePreference, probe],
  );
  // One bigint or null. Both compare by value, so the title bar renders again only when the
  // total changes, and not on each edit that keeps it. It adds the segments that the count
  // counts (ADR 066).
  const selectSegmentTotal = useCallback(
    (state: TimelineStoreState) =>
      totalExportSegments(state, probe ?? null, timecodeDisplay),
    [probe, timecodeDisplay],
  );
  const segmentTotal = useTimelineStore(selectSegmentTotal);
  // The button and the File menu item read one view, so their disabled states are equal.
  const exportAction = presentExportAction({
    hasMedia: media !== null,
    exportStatus,
    exportTracking,
    segmentCount,
    segmentTotal,
    display: timecodeDisplay,
  });
  const exportLabelText = labelTextOf(exportAction.label, t);
  const exportReasonText = exportAction.reason === null ? null : t(exportAction.reason);
  // The line that the tooltip adds to the button name. A disabled button takes no hover and
  // no focus, so the button also names this text in `aria-describedby`.
  const exportDescription =
    exportReasonText ??
    (exportAction.label.key === "titleBar.action.export" ? null : exportLabelText);
  const exportDescriptionId = useId();

  // The Open action (ADR 072). The empty preview offers the same action through its Open
  // button, and the key and the macOS item run it too.
  const handleOpenMedia = useOpenMediaAction();

  // macOS draws its own window buttons, so only the other platforms read the maximized state.
  // macOS hides those buttons in full screen, so only macOS reads the full-screen state. The
  // focus state goes to <html> for the whole window, so this component does not read it.
  const { maximized, fullscreen } = useWindowState({
    trackMaximized: !isMac,
    trackFullscreen: isMac,
  });
  const maximizeControl = resolveMaximizeControl(maximized);

  // While an export runs or waits, the flow sets up an export that joins the queue
  // (`openExportFlow`, ADR 049).
  const handleExport = () => {
    void openExportFlow({
      setModalOpen: setExportDialogOpen,
      // The save dialog of an export with video and the open dialog list the same file
      // kind, so both read the one `dialog.videoFilter` label. A second key with the same
      // text would drift. An audio-only export lists audio files (ADR 036).
      filterName: t("dialog.videoFilter"),
      audioFilterName: t("dialog.audioFilter"),
    });
  };

  // The item runs the plan of its action when the user selects it: the shared planner of the key
  // table, with the trim locks, and with no test for an open overlay, because the menu is one
  // (`planMenuItemCommand`). Save As, Autosaves, Recognize Speech and Save Subtitles have no key,
  // and the same planner plans them. The state is read again at the selection, so a lock that
  // started after the render still holds.
  const runMenuAction = (action: ShortcutAction) => {
    const command = planMenuItemCommand(action, readShortcutSnapshot());
    if (command !== null) {
      runShortcutCommand(command);
    }
  };

  const handleSave = () => {
    runMenuAction("saveProject");
  };

  const handleSaveAs = () => {
    runMenuAction("saveProjectAs");
  };

  // The Autosaves dialog (ADR 089). The item is always enabled, as Open is: the dialog does not
  // open in the cases in which the Open action does nothing (`autosavesDialog.open`).
  const handleAutosaves = () => {
    runMenuAction("openAutosaves");
  };

  // The Recognize Speech dialog (ADR 085), on macOS only. The item has the condition of Export,
  // open media, and its plan reads that condition again at the selection.
  const handleRecognizeSpeech = () => {
    runMenuAction("recognizeSpeech");
  };

  // Save Subtitles (ADR 085), on macOS only. The item is enabled while the result of the page is
  // current, and the save tests that again at the selection (`subtitleSave.start`).
  const handleSaveSubtitles = () => {
    runMenuAction("saveSubtitles");
  };

  const handleMinimize = () => {
    void getCurrentWindow().minimize();
  };

  const handleMaximize = () => {
    void getCurrentWindow().toggleMaximize();
  };

  const handleClose = () => {
    void getCurrentWindow().close();
  };

  // While a dialog is open, a press on the bar leaves the focus in the dialog. The click of a
  // window button still happens, and the drag script of Tauri still moves the window.
  const handleBarMouseDown = (event: MouseEvent<HTMLElement>) => {
    if (keepsFocusOnPress(modal, event.target)) {
      event.preventDefault();
    }
  };

  return (
    // The window buttons and the title text dim while the window does not have the focus.
    // `useWindowState` writes that state on <html>, and the `window-inactive:` classes read it.
    // The marker lets a dialog tell a press on the bar from a press outside the dialog.
    <header
      {...TITLE_BAR_MARKER}
      data-tauri-drag-region="deep"
      onMouseDown={handleBarMouseDown}
      className={cn(
        // The position of the macOS window buttons depends on this height and this border.
        // `src-tauri/src/traffic_lights.rs` computes it when the application starts, from
        // `TITLE_BAR_CONTENT_HEIGHT` (39, this height less the border), and
        // `titleBarLayout.ts` holds the same numbers and the fallback. A change to either one
        // must change both files. A modal overlay starts below this height
        // (`--title-bar-height` in globals.css), so a change of the height changes it too.
        // The size of the main window at start repeats the height
        // (`src-tauri/src/main_window.rs`, ADR 081), and `startupWindowSize.test.ts` reads it
        // from the literal below, the first one of this call.
        "relative flex h-10 shrink-0 items-center justify-between border-b border-border bg-chrome text-xs select-none",
        // The reserved width for the native macOS window buttons, which
        // titleBarStyle: "Overlay" draws over the top left of the web view. It is free again
        // in full screen, where macOS hides them.
        resolveTitleBarPadding({ isMac, fullscreen }),
        modal.barClass,
      )}
    >
      {/* Left: File menu (constant), plus app icon, title, and separator on non-macOS platforms */}
      <div className="flex items-center gap-2.5">
        {/* On macOS the application identity belongs to the menu bar, so a
            document window's title bar shows the document name only. The
            center zone already shows the file name, so it carries that role. */}
        {!isMac && (
          <>
            <img
              src={appIcon}
              alt=""
              draggable={false}
              className="size-[22px] shrink-0"
            />
            <span
              className={cn(
                "text-sm font-medium text-chrome-foreground",
                INACTIVE_TITLE_TEXT_CLASS,
              )}
            >
              {t("app.name")}
            </span>
            <Separator orientation="vertical" className="h-4 bg-chrome-border" />
          </>
        )}
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            {/* The label and the chevron dim with the title while the window is inactive.
                Hover and the open menu keep the accent colours of the chrome variant. */}
            <Button
              // The dialog of a save that failed gives the focus back here when the item that
              // opened it is gone (`ProjectSaveErrorDialog`).
              {...TITLE_BAR_FILE_MENU_MARKER}
              variant="chrome"
              size="xs"
              className={cn(
                "px-1.5 window-inactive:text-muted-foreground-inactive",
                modal.appControlClass,
              )}
            >
              {t("titleBar.menu.file")}
              <ChevronDown className="size-3" />
            </Button>
          </DropdownMenuTrigger>
          {/* The menu is wider than its trigger, so a label and its key fit on one row. The
              key text is hidden from assistive technology, because each item declares the
              same key in aria-keyshortcuts. */}
          <DropdownMenuContent align="start" className="w-auto min-w-48">
            <DropdownMenuItem
              onClick={handleOpenMedia}
              aria-keyshortcuts={openMediaShortcut?.aria}
            >
              {t("titleBar.menu.openMedia")}
              {openMediaShortcut && (
                <DropdownMenuShortcut aria-hidden="true">
                  {openMediaShortcut.keys}
                </DropdownMenuShortcut>
              )}
            </DropdownMenuItem>
            {/* Save and Save As of the project (ADR 072). Save As has no key. */}
            <DropdownMenuItem
              disabled={!canSave}
              onClick={handleSave}
              aria-keyshortcuts={saveShortcut?.aria}
            >
              {t("titleBar.menu.save")}
              {saveShortcut && (
                <DropdownMenuShortcut aria-hidden="true">
                  {saveShortcut.keys}
                </DropdownMenuShortcut>
              )}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={!canSaveAs} onClick={handleSaveAs}>
              {t("titleBar.menu.saveAs")}
            </DropdownMenuItem>
            {/* The list of the autosaves (ADR 089). It has no key. */}
            <DropdownMenuItem onClick={handleAutosaves}>
              {t("titleBar.menu.autosaves")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              disabled={exportAction.disabled}
              onClick={handleExport}
              aria-keyshortcuts={exportShortcut?.aria}
            >
              {t("titleBar.menu.export")}
              {exportShortcut && (
                <DropdownMenuShortcut aria-hidden="true">
                  {exportShortcut.keys}
                </DropdownMenuShortcut>
              )}
            </DropdownMenuItem>
            {/* The recognition of speech (ADR 085) runs on macOS only, so Windows has no item.
                It has no key. */}
            {recognizeSpeechItem.shown && (
              <DropdownMenuItem
                disabled={!recognizeSpeechItem.enabled}
                onClick={handleRecognizeSpeech}
              >
                {t("titleBar.menu.recognizeSpeech")}
              </DropdownMenuItem>
            )}
            {/* Save Subtitles (ADR 085) follows Recognize Speech, on macOS only. It has no key.
                The item reads the stores of a recognition, so it renders only on macOS, and only
                while the menu is open or plays its close animation. */}
            {isMac && <SaveSubtitlesMenuItem onSelect={handleSaveSubtitles} />}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>

      {/* Centre: the name of the project file when the project has one (ADR 072), the open
          file and its segment count. With no media and no project file, macOS shows the
          application name here, because its left zone does not (ADR 020). Every other
          platform shows the name in the left zone, so the centre stays empty. */}
      {/* While a dialog is open, the file title takes no pointer either: its path tooltip would
          become the top layer, and the first Escape would close the tooltip, not the dialog. A
          press falls through to the bar and moves the window. */}
      <div
        className={cn(
          "absolute left-1/2 flex max-w-[min(42vw,560px)] -translate-x-1/2 items-center text-xs text-muted-foreground",
          INACTIVE_MUTED_TEXT_CLASS,
          modal.appControlClass,
        )}
      >
        {projectTitle !== null && (
          <TitleBarProject project={projectTitle} separated={media !== null} />
        )}
        {media ? (
          <TitleBarFile
            fileName={media.fileName}
            path={media.path}
            segmentCount={segmentCount}
          />
        ) : (
          isMac && projectTitle === null && <span>{t("app.name")}</span>
        )}
      </div>

      {/* Right: Export button (constant), plus window controls on non-macOS platforms. The
          zone takes the full bar height, so the window buttons can fill it. */}
      <div className="flex items-center gap-1 self-stretch">
        {/* A disabled button takes no pointer events, so its own tooltip could never open.
            The span around it is the tooltip trigger: it takes the pointer while the button
            is disabled, and the events of an enabled button reach it by bubbling. The span
            has no tabIndex, so the Tab order does not change. The span is not a control, so
            it opts out of the window drag: a press on the disabled button does not move the
            window (ADR 020). While a dialog is open, the span takes no pointer, so a press
            there reaches the bar and moves the window. */}
        <Tooltip>
          <TooltipTrigger asChild>
            <span
              className={cn("inline-flex", modal.appControlClass)}
              data-tauri-drag-region="false"
            >
              <Button
                size="sm"
                variant="default"
                disabled={exportAction.disabled}
                onClick={handleExport}
                aria-describedby={exportDescription ? exportDescriptionId : undefined}
                aria-keyshortcuts={exportShortcut?.aria}
              >
                {/* While a run is active, the icon is a spinner. */}
                {exportAction.busy ? (
                  <Loader2 className="animate-spin motion-reduce:animate-none" />
                ) : (
                  <FileOutput />
                )}
                {t("titleBar.action.export")}
              </Button>
              {exportDescription && (
                <span id={exportDescriptionId} className="sr-only">
                  {exportDescription}
                </span>
              )}
            </span>
          </TooltipTrigger>
          <ShortcutTooltipContent
            label={exportLabelText}
            keys={exportShortcut?.keys}
            reason={exportReasonText}
          />
        </Tooltip>
        {!isMac && (
          // The margin keeps the filled Export button apart from the hover fill of the
          // minimize button. The group and its buttons stretch to the bar height.
          <div className="ml-2 flex self-stretch">
            <button
              type="button"
              onClick={handleMinimize}
              aria-label={t("window.minimize")}
              className={cn(WINDOW_BUTTON_CLASS, WINDOW_BUTTON_FILL_CLASS)}
            >
              <MinimizeGlyph className={WINDOW_GLYPH_CLASS} />
            </button>
            <button
              type="button"
              onClick={handleMaximize}
              aria-label={t(maximizeControl.labelKey)}
              className={cn(WINDOW_BUTTON_CLASS, WINDOW_BUTTON_FILL_CLASS)}
            >
              {maximizeControl.glyph === "restore" ? (
                <RestoreGlyph className={WINDOW_GLYPH_CLASS} />
              ) : (
                <MaximizeGlyph className={WINDOW_GLYPH_CLASS} />
              )}
            </button>
            <button
              type="button"
              onClick={handleClose}
              aria-label={t("window.close")}
              className={cn(WINDOW_BUTTON_CLASS, CLOSE_BUTTON_FILL_CLASS)}
            >
              <CloseGlyph className={WINDOW_GLYPH_CLASS} />
            </button>
          </div>
        )}
      </div>
      <ExportDialog open={exportDialogOpen} onOpenChange={setExportDialogOpen} />
    </header>
  );
}

/** The first tooltip line of the export action. */
function labelTextOf(label: ExportActionLabel, t: TFunction): string {
  switch (label.key) {
    case "titleBar.exportTooltip.exportSegments":
      return t(label.key, { count: label.count, duration: label.duration });
    default:
      return t(label.key);
  }
}

interface TitleBarProjectProps {
  readonly project: ProjectTitle;
  /** True when the name of the video follows, so a separator shows after the project name. */
  readonly separated: boolean;
}

/**
 * The name of the project file in the centre zone, in front of the name of the video (ADR 072).
 *
 * A modified project has a dot in front of the name. The dot is hidden from assistive
 * technology, and a catalog message that says that the project has changes that are not saved
 * takes the place of the name and the dot. The stem truncates and the extension does not, as for
 * the video. The name is not a control, as the file title is not: it takes no focus and no click,
 * so a press on it still drags the window (ADR 020).
 */
function TitleBarProject({ project, separated }: TitleBarProjectProps) {
  const { t } = useTranslation();
  const { stem, extension } = splitFileName(project.fileName);
  return (
    <div className="flex min-w-0 shrink items-center gap-1.5">
      <span
        aria-hidden={project.modified ? "true" : undefined}
        className={cn(
          "flex min-w-0 font-medium text-chrome-foreground",
          INACTIVE_TITLE_TEXT_CLASS,
        )}
      >
        {project.modified && <span className="shrink-0 pr-1">•</span>}
        <span className="truncate">{stem}</span>
        <span
          className={cn("shrink-0 text-muted-foreground", INACTIVE_MUTED_TEXT_CLASS)}
        >
          {extension}
        </span>
      </span>
      {project.modified && (
        <span className="sr-only">
          {t("titleBar.project.modified", { name: project.fileName })}
        </span>
      )}
      {separated && (
        <span aria-hidden="true" className="shrink-0 pr-1.5">
          —
        </span>
      )}
    </div>
  );
}

interface TitleBarFileProps {
  readonly fileName: string;
  readonly path: string;
  readonly segmentCount: number;
}

/**
 * The name of the open file in the centre zone, with its full path in a tooltip.
 *
 * The stem truncates and the extension does not, so a long name keeps its extension.
 *
 * The title is not a control: it takes no focus and no click, so a press on it still drags
 * the window (ADR 020). The Tauri drag script treats an element with a `tabindex` as
 * clickable and does not start a drag on it. A focusable title would therefore stop the
 * window drag. For version 1 the full path is available on hover only. A place that the
 * keyboard can reach is a later step.
 *
 * The tooltip is controlled, because a press on the title can start a window drag. Radix
 * closes a tooltip that is open at the press, but it does not cancel the delay timer, and
 * the pointer does not leave the title while the window moves with it. Without the
 * suppression, the tooltip would open during or after the drag. A press suppresses the
 * tooltip until the pointer leaves the title.
 */
function TitleBarFile({ fileName, path, segmentCount }: TitleBarFileProps) {
  const { t } = useTranslation();
  const { stem, extension } = splitFileName(fileName);
  const [open, setOpen] = useState(false);
  const suppressedRef = useRef(false);

  const handleOpenChange = (next: boolean) => {
    if (next && suppressedRef.current) {
      return;
    }
    setOpen(next);
  };

  const handlePointerDown = () => {
    suppressedRef.current = true;
    setOpen(false);
  };

  const handlePointerLeave = () => {
    suppressedRef.current = false;
  };

  return (
    <Tooltip
      open={open}
      onOpenChange={handleOpenChange}
      delayDuration={PATH_TOOLTIP_DELAY_MS}
    >
      <TooltipTrigger
        asChild
        onPointerDown={handlePointerDown}
        onPointerLeave={handlePointerLeave}
      >
        <div className="flex min-w-0 items-center gap-1.5">
          <span
            className={cn(
              "flex min-w-0 font-medium text-chrome-foreground",
              INACTIVE_TITLE_TEXT_CLASS,
            )}
          >
            <span className="truncate">{stem}</span>
            <span
              className={cn(
                "shrink-0 text-muted-foreground",
                INACTIVE_MUTED_TEXT_CLASS,
              )}
            >
              {extension}
            </span>
          </span>
          {segmentCount > 0 && (
            <>
              <span aria-hidden="true" className="shrink-0">
                ·
              </span>
              <span className="shrink-0 whitespace-nowrap">
                {t("titleBar.source.segmentCount", { count: segmentCount })}
              </span>
            </>
          )}
        </div>
      </TooltipTrigger>
      <TooltipContent
        side="bottom"
        sideOffset={PATH_TOOLTIP_OFFSET}
        className="max-w-[min(80vw,720px)] font-mono break-all"
      >
        {path}
      </TooltipContent>
    </Tooltip>
  );
}
