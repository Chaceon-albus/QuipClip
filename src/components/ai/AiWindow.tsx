import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { closeAiWindow } from "@/features/mcp/client";
import { createAiWindowController } from "./aiWindowController";
import { setAiWindowTitle, showAiWindow, startAiCloseKey } from "./aiWindowSetup";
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
 * The window starts hidden, and the view shows it after its first render.
 */
export function AiWindow() {
  const { t, i18n } = useTranslation();
  const [controller] = useState(() => createAiWindowController());
  const view = useStore(controller.monitor.store);
  const pairing = useStore(controller.pairing.store);
  const state = useStore(controller.store);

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
    void showAiWindow();
  }, []);

  return (
    <AiWindowView view={view} pairing={pairing} state={state} actions={controller} />
  );
}
