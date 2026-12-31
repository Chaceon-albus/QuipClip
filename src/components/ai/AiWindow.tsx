import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { closeAiWindow } from "@/features/mcp/client";
import { createAiWindowController } from "./aiWindowController";
import { setAiWindowTitle, startAiCloseKey } from "./aiWindowSetup";
import { isAiContentReady, startAiWindowSize, type AiWindowSize } from "./aiWindowSize";
import { AiWindowView } from "./AiWindowView";

/**
 * The AI window: it lets AI tools on this computer connect to QuipClip through a local MCP server.
 * `AiWindowRoot` renders it as the whole page of the window that Rust builds with the label `ai`. The
 * window has the system title bar, so this view has no title and no close control.
 *
 * The server belongs to Rust and not to this page. It continues to run after the window closes, and
 * the page reads its status when it opens again. Escape closes the window. The page has no part in a
 * close from the title bar.
 *
 * The window starts hidden. It shows when its height fits the first content, or after a short time
 * without that content. The height then follows the content (`aiWindowSize.ts`, ADR 120).
 */
export function AiWindow() {
  const { t, i18n } = useTranslation();
  const [controller] = useState(() => createAiWindowController());
  const view = useStore(controller.monitor.store);
  const pairing = useStore(controller.pairing.store);
  const state = useStore(controller.store);
  const scrollerRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const sizeRef = useRef<AiWindowSize | null>(null);

  useEffect(() => controller.start(), [controller]);

  useEffect(
    () =>
      startAiCloseKey(window, () => {
        void closeAiWindow();
      }),
    [],
  );

  // The window title follows the language.
  const resolvedLanguage = i18n.resolvedLanguage;
  useEffect(() => {
    void setAiWindowTitle(t("aiWindow.title"));
  }, [t, resolvedLanguage]);

  useEffect(() => {
    const scroller = scrollerRef.current;
    const content = contentRef.current;
    if (scroller === null || content === null) {
      return undefined;
    }
    const size = startAiWindowSize({ scroller, content });
    sizeRef.current = size;
    return () => {
      sizeRef.current = null;
      size.stop();
    };
  }, []);

  // This effect is after the one that starts the fit. The page has the content of this render now.
  const isReady = isAiContentReady(view, pairing);
  useEffect(() => {
    if (isReady) {
      sizeRef.current?.reveal();
    }
  }, [isReady]);

  return (
    // The page scrolls only while the window cannot be high enough (`aiWindowSize.ts`).
    <div
      ref={scrollerRef}
      className="h-screen w-screen overflow-x-hidden overflow-y-auto bg-background"
    >
      {/* The width is the one of the window and not of the scroller. A scroll bar then covers a part of
          the padding, and it cannot wrap a text and change the height. */}
      <div ref={contentRef} className="flow-root w-screen">
        <AiWindowView
          view={view}
          pairing={pairing}
          state={state}
          actions={controller}
        />
      </div>
    </div>
  );
}
