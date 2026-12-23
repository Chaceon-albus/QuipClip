import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useStore } from "zustand";
import { getShortcutPlatform } from "@/components/layout/shortcutBindings";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  readSubtitleList,
  startCurrentSubtitleListener,
  startSubtitleListListener,
} from "@/features/speech/subtitlesWindow";
import { SubtitleList } from "./SubtitleList";
import {
  createSubtitlesWindowController,
  type SubtitleMenu,
  type SubtitlesWindowController,
} from "./subtitlesWindowController";

/** The Tauri window of this page, or null outside the Tauri shell. */
function getNativeWindow(): ReturnType<typeof getCurrentWindow> | null {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

/**
 * The menu of a subtitle, at the pointer. It is a menu of the page, as the menu of a video on the
 * timeline is. The menu of a timeline segment is a native menu, and this window has no permission
 * for one (`capabilities/subtitles.json`).
 *
 * The menu opens under the pointer or above it, and it moves sideways to stay in the window, which
 * can be narrower than two menus. The press that opens the menu can end on its item, because the
 * menu moves while it opens and the user can move the pointer. That release does not choose the
 * item.
 *
 * The menu closes when the window changes its size, because its place can then be out of the window.
 */
function SubtitleRowMenu({
  controller,
  onClosed,
}: {
  controller: SubtitlesWindowController;
  onClosed: () => void;
}) {
  const { t } = useTranslation();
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
        <DropdownMenuItem
          // Radix also chooses the item for a release whose press was at another place, and this
          // stops only that. A click, which has the press and the release on the item, still
          // chooses it.
          onPointerUp={(event) => {
            event.preventDefault();
          }}
          onSelect={controller.jumpFromMenu}
        >
          {t("subtitlesWindow.goTo")}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * The subtitle window (ADR 091). `SubtitlesWindowRoot` renders it as the whole page of the window
 * that Rust builds with the label `subtitles`. The window has the system title bar, so this view
 * has no title and no close control. The page has no part in the close of the window.
 *
 * The window starts hidden, and the view shows it after its first render. The view reads the list
 * and the current row when it listens for new ones, so it misses none (`startSubtitleListListener`
 * and `startCurrentSubtitleListener`).
 */
export function SubtitlesWindow() {
  const { t, i18n } = useTranslation();
  const [controller] = useState(() =>
    createSubtitlesWindowController({ platform: getShortcutPlatform() }),
  );
  const phase = useStore(controller.store, (state) => state.phase);
  const rowCount = useSyncExternalStore(
    controller.viewport.subscribe,
    () => controller.viewport.getView().model.rowCount,
  );
  // Before the first answer the window shows nothing, so it does not say for a moment that there
  // are no subtitles.
  const content = phase !== "list" ? phase : rowCount > 0 ? "rows" : "empty";
  const listRef = useRef<HTMLDivElement>(null);
  const focusList = useCallback(() => {
    listRef.current?.focus({ preventScroll: true });
  }, []);

  useEffect(
    () =>
      startSubtitleListListener({
        onList: controller.showList,
        read: async () => {
          const result = await readSubtitleList();
          if (result.kind === "failed") {
            controller.readWithoutList("failed");
          } else if (result.list === null) {
            controller.readWithoutList("empty");
          }
          return result;
        },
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
      // The button Show Current Subtitle is the only button of the page.
      const isOnButton =
        event.target instanceof Element && event.target.closest("button") !== null;
      if (controller.pressKey(event, isOnButton)) {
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
      {content === "rows" ? (
        <SubtitleList controller={controller} listRef={listRef} />
      ) : null}
      {content === "empty" || content === "unread" ? (
        <p className="m-auto px-6 text-center text-sm text-muted-foreground">
          {t(
            content === "empty"
              ? "subtitlesWindow.empty"
              : "subtitlesWindow.readFailed",
          )}
        </p>
      ) : null}
      <SubtitleRowMenu controller={controller} onClosed={focusList} />
    </div>
  );
}
