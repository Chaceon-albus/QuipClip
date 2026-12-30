import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type PointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useStore } from "zustand";
import { getShortcutPlatform } from "@/components/layout/shortcutBindings";
import {
  formatAriaKeyShortcut,
  formatShortcut,
  resolveShortcutKeyNames,
  shortcutFor,
} from "@/components/layout/shortcutLabels";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  startCurrentSubtitleListener,
  startSubtitleListListener,
} from "@/features/speech/subtitlesWindow";
import { ReplaceSubtitlesDialog } from "./ReplaceSubtitlesDialog";
import { presentSubtitleEditFailure } from "./subtitleEditPresenter";
import { createSubtitleFilesController } from "./subtitleFilesController";
import { presentSubtitleFilesNotice } from "./subtitleFilesPresenter";
import { SubtitleList } from "./SubtitleList";
import { presentSubtitleRecognizeFailure } from "./subtitleRecognizePresenter";
import { SubtitlesBar } from "./SubtitlesBar";
import { canGoToCurrentTime } from "./subtitlesBarModel";
import { presentSubtitlesContent } from "./subtitlesContentModel";
import { SubtitlesGuide, SubtitlesRecognitionProgress } from "./SubtitlesGuide";
import { SubtitlesNotice } from "./SubtitlesNotice";
import {
  createSubtitlesWindowController,
  type SubtitleMenu,
  type SubtitleMenuItem,
  type SubtitlesWindowController,
} from "./subtitlesWindowController";
import { subtitlesKeyFocusOf } from "./subtitlesWindowKeys";

/** The Tauri window of this page, or null outside the Tauri shell. */
function getNativeWindow(): ReturnType<typeof getCurrentWindow> | null {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

/** The platform of the key labels and of the key table. */
const PLATFORM = getShortcutPlatform();

/**
 * The items of the menu of a subtitle. Edit Text and Delete have the keys of Rename… and of Delete
 * Segment in the main window (ADR 095), so the items show those keys.
 */
const EDIT_SHORTCUT = shortcutFor("renameSegment", PLATFORM);
const DELETE_SHORTCUT = shortcutFor("deleteSegment", PLATFORM);

/**
 * The menu of a subtitle, at the pointer. It is a menu of the page, as the menu of a video on the
 * timeline is. The menu of a timeline segment is a native menu, and this window has no permission
 * for one (`capabilities/subtitles.json`).
 *
 * The menu opens under the pointer or above it, and it moves sideways to stay in the window, which
 * can be narrower than two menus. The press that opens the menu can end on an item, because the
 * menu moves while it opens and the user can move the pointer. That release does not choose the
 * item.
 *
 * The menu closes when the window changes its size, because its place can then be out of the window.
 *
 * Delete is last, after a separator, as in the menu of a segment. The page starts no edit and no deletion
 * while an import or an export runs (`isRunning`), so the two items are disabled then.
 */
function SubtitleRowMenu({
  controller,
  isRunning,
  onClosed,
}: {
  controller: SubtitlesWindowController;
  isRunning: boolean;
  onClosed: () => void;
}) {
  const { t } = useTranslation();
  const keyNames = resolveShortcutKeyNames((key) => t(key));
  const menu = useStore(controller.store, (state) => state.menu);
  // The menu keeps its place while it fades out.
  const [place, setPlace] = useState<SubtitleMenu | null>(menu);
  if (menu !== null && menu !== place) {
    setPlace(menu);
  }
  useEffect(() => {
    window.addEventListener("resize", controller.closeMenu);
    return () => {
      window.removeEventListener("resize", controller.closeMenu);
    };
  }, [controller]);
  const itemProps = (item: SubtitleMenuItem) => ({
    // Radix also chooses an item for a release whose press was at another place, and this stops only
    // that. A click, which has the press and the release on the item, still chooses it.
    onPointerUp: (event: PointerEvent) => {
      event.preventDefault();
    },
    onSelect: () => {
      controller.chooseFromMenu(item);
    },
  });
  /** The key of an item. Assistive technology gets it from `aria-keyshortcuts`. */
  const keyOf = (shortcut: typeof EDIT_SHORTCUT) =>
    shortcut === null ? null : (
      <DropdownMenuShortcut aria-hidden="true">
        {formatShortcut(shortcut, PLATFORM, keyNames)}
      </DropdownMenuShortcut>
    );
  const ariaKeyOf = (shortcut: typeof EDIT_SHORTCUT) =>
    shortcut === null ? undefined : formatAriaKeyShortcut(shortcut, PLATFORM);
  return (
    <DropdownMenu
      // A right click on another row closes this menu and opens the next one in one event. A menu
      // that is still fading out would keep its old place and would not take the focus.
      key={place?.opening ?? 0}
      open={menu !== null}
      onOpenChange={(open) => {
        if (!open) {
          controller.closeMenu();
        }
      }}
    >
      <DropdownMenuTrigger asChild>
        <span
          aria-hidden="true"
          tabIndex={-1}
          className="pointer-events-none fixed"
          style={{ left: place?.x ?? 0, top: place?.y ?? 0 }}
        />
      </DropdownMenuTrigger>
      <DropdownMenuContent
        // The trigger is only a place, so the menu has a name of its own.
        aria-labelledby={undefined}
        aria-label={t("subtitlesWindow.title")}
        collisionPadding={8}
        className="w-max"
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          if (controller.store.getState().menu === null) {
            onClosed();
          }
        }}
      >
        <DropdownMenuItem {...itemProps("goTo")}>
          {t("subtitlesWindow.goTo")}
        </DropdownMenuItem>
        <DropdownMenuItem
          {...itemProps("editText")}
          disabled={isRunning}
          aria-keyshortcuts={ariaKeyOf(EDIT_SHORTCUT)}
        >
          {t("subtitlesWindow.editText")}
          {keyOf(EDIT_SHORTCUT)}
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem
          {...itemProps("delete")}
          variant="destructive"
          disabled={isRunning}
          aria-keyshortcuts={ariaKeyOf(DELETE_SHORTCUT)}
        >
          {t("subtitlesWindow.delete")}
          {keyOf(DELETE_SHORTCUT)}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * The subtitle window (ADR 091): the bar with the recognition (ADR 111), the import and the export (ADR
 * 094), the notice of the last one or of an edit that changed nothing (ADR 095), and the list. In the place
 * of an empty list, it shows the guide or the recognition that runs (`presentSubtitlesContent`).
 * `SubtitlesWindowRoot` renders it as the whole page of the window that Rust builds with the label
 * `subtitles`. The window has the system title bar, so this view has no title and no close control. The
 * page has no part in the close of the window.
 *
 * The window starts hidden, and the view shows it after its first render. The view reads the list
 * and the current row when it listens for new ones, so it misses none (`startSubtitleListListener`
 * and `startCurrentSubtitleListener`).
 *
 * After a menu, the question or the notice closes, an open field takes the focus, or else the list. With
 * no list, the button of the guide or the first button of the bar that is enabled takes it. After the
 * question, it does so only when
 * the user started the import with the keyboard.
 */
export function SubtitlesWindow() {
  const { t, i18n } = useTranslation();
  const [files] = useState(() => createSubtitleFilesController());
  const [controller] = useState(() =>
    createSubtitlesWindowController({
      platform: PLATFORM,
      files,
    }),
  );
  const phase = useStore(controller.store, (state) => state.phase);
  const videos = useStore(controller.store, (state) => state.videos);
  const canGoToCurrent = useStore(controller.store, canGoToCurrentTime);
  const isRunning = useStore(files.store, (state) => state.isRunning);
  const filesNotice = useStore(files.store, (state) => state.notice);
  const editFailure = useStore(controller.store, (state) => state.editFailure);
  const recognizeFailure = useStore(
    controller.store,
    (state) => state.recognizeFailure,
  );
  // At most one of the three is there.
  const notice =
    editFailure !== null
      ? presentSubtitleEditFailure(editFailure)
      : recognizeFailure !== null
        ? presentSubtitleRecognizeFailure(recognizeFailure)
        : filesNotice !== null
          ? presentSubtitleFilesNotice(filesNotice)
          : null;
  const recognition = useStore(controller.store, (state) => state.recognition);
  const rowCount = useSyncExternalStore(
    controller.viewport.subscribe,
    () => controller.viewport.getView().model.rowCount,
  );
  const content = presentSubtitlesContent({ phase, rowCount, videos, recognition });
  const listRef = useRef<HTMLDivElement>(null);
  const fieldRef = useRef<HTMLTextAreaElement>(null);
  const guideRef = useRef<HTMLButtonElement>(null);
  const recognizeRef = useRef<HTMLButtonElement>(null);
  const importRef = useRef<HTMLButtonElement>(null);
  const exportRef = useRef<HTMLButtonElement>(null);
  /** The element that takes the focus when the element that has it goes away. */
  const focusTarget = useCallback(
    (): HTMLElement | null =>
      // The field takes no input during a save.
      (fieldRef.current?.readOnly === false ? fieldRef.current : null) ??
      listRef.current ??
      [
        guideRef.current,
        recognizeRef.current,
        importRef.current,
        exportRef.current,
      ].find((button) => button !== null && !button.disabled) ??
      null,
    [],
  );
  const restoreFocus = useCallback(() => {
    focusTarget()?.focus({ preventScroll: true });
  }, [focusTarget]);
  const focusList = useCallback(() => {
    listRef.current?.focus({ preventScroll: true });
  }, []);

  // The start of a task disables the first three buttons of the bar. When one of them has the focus, it
  // gets no key then. The list takes the focus when there is one. If not, a button takes it at the end of the
  // task, but only when the user started the task with the keyboard. After a click, the button would
  // show the ring of the keyboard focus.
  const startedWithKeyboard = useRef(false);
  useEffect(
    () =>
      files.store.subscribe((state, before) => {
        // The buttons are not disabled yet. A web view can take the focus from a button when it
        // becomes disabled, so the effect below would be too late.
        if (state.isRunning && !before.isRunning) {
          startedWithKeyboard.current =
            document.activeElement?.matches(":focus-visible") === true;
        }
      }),
    [files],
  );
  /** The element that takes the focus at the end of the question and of the task. */
  const taskFocusTarget = useCallback(
    () => listRef.current ?? (startedWithKeyboard.current ? focusTarget() : null),
    [focusTarget],
  );
  // An element that had the focus can also go away with the content, and Go to Current Time becomes disabled
  // when the list follows the current subtitle again. The list takes the focus then.
  useEffect(() => {
    const active = document.activeElement;
    if (active === null || active === document.body || active.matches(":disabled")) {
      taskFocusTarget()?.focus({ preventScroll: true });
    }
  }, [isRunning, canGoToCurrent, content.kind, taskFocusTarget]);

  useEffect(
    () =>
      startSubtitleListListener({
        onList: controller.showList,
        onNoList: controller.readWithoutList,
        needsList: controller.needsList,
      }),
    [controller],
  );

  useEffect(
    () => startCurrentSubtitleListener({ onCurrent: controller.showCurrent }),
    [controller],
  );

  // The keys work wherever the focus is. The capture phase on the window comes before each other
  // handler, as in the key layer of the main window (ADR 021).
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const focus = subtitlesKeyFocusOf(
        event.target instanceof Element ? event.target : null,
      );
      if (controller.pressKey(event, focus)) {
        event.preventDefault();
        event.stopPropagation();
      }
    };
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => {
      window.removeEventListener("keydown", onKeyDown, { capture: true });
    };
  }, [controller]);

  // The window title follows the language. The system draws it in the title bar, and on macOS also
  // in the Window menu.
  const resolvedLanguage = i18n.resolvedLanguage;
  useEffect(() => {
    void getNativeWindow()
      ?.setTitle(t("subtitlesWindow.title"))
      .catch(() => {
        // The title stays as it is. Rust gave the window the English title.
      });
  }, [t, resolvedLanguage]);

  // The window starts hidden. It shows after the first render and takes the focus, so the keys
  // reach the list at once.
  useEffect(() => {
    const nativeWindow = getNativeWindow();
    if (nativeWindow === null) {
      return;
    }
    void nativeWindow
      .show()
      .then(() => nativeWindow.setFocus())
      .then(focusList)
      .catch((error: unknown) => {
        console.error("Failed to show the subtitle window:", error);
      });
  }, [focusList]);

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-background text-foreground">
      <SubtitlesBar
        controller={controller}
        files={files}
        recognizeRef={recognizeRef}
        importRef={importRef}
        exportRef={exportRef}
        onMenuClosed={restoreFocus}
      />
      {notice === null ? null : (
        <SubtitlesNotice
          view={notice}
          onClose={controller.closeNotice}
          onFocusLost={restoreFocus}
        />
      )}
      {content.kind === "rows" ? (
        <SubtitleList controller={controller} listRef={listRef} fieldRef={fieldRef} />
      ) : (
        // In a low window with a notice, the content can be higher than the place for it.
        <div className="relative flex min-h-0 flex-1 overflow-y-auto">
          {content.kind === "text" ? (
            <p className="m-auto px-6 text-center text-sm text-balance text-muted-foreground">
              {t(content.key)}
            </p>
          ) : null}
          {content.kind === "guide" ? (
            <SubtitlesGuide
              controller={controller}
              files={files}
              view={content}
              buttonRef={guideRef}
              onMenuClosed={restoreFocus}
            />
          ) : null}
          {content.kind === "progress" ? (
            <SubtitlesRecognitionProgress
              controller={controller}
              files={files}
              recognition={content.recognition}
            />
          ) : null}
        </div>
      )}
      <SubtitleRowMenu
        controller={controller}
        isRunning={isRunning}
        onClosed={restoreFocus}
      />
      <ReplaceSubtitlesDialog
        files={files}
        videos={videos}
        focusAfterClose={taskFocusTarget}
      />
    </div>
  );
}
