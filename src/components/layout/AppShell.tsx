import { useEffect, useRef } from "react";
import { AutosavesDialog } from "@/components/layout/AutosavesDialog";
import { DropOverlay } from "@/components/layout/DropOverlay";
import { startExportAttentionSync } from "@/components/layout/exportAttentionSync";
import { ProjectOpenDialog } from "@/components/layout/ProjectOpenDialog";
import { ProjectSaveErrorDialog } from "@/components/layout/ProjectSaveErrorDialog";
import { QuitGuardDialog } from "@/components/layout/QuitGuardDialog";
import { MatchPromptDialog } from "@/components/layout/MatchPromptDialog";
import { startMatchPrompt } from "@/components/layout/matchPromptController";
import { runMcpAction } from "@/components/layout/mcpActionsPage";
import { mcpWorkflowRunners } from "@/components/layout/mcpWorkflowPage";
import { StatusBar } from "@/components/layout/StatusBar";
import { TimelineArea } from "@/components/layout/TimelineArea";
import { TitleBar } from "@/components/layout/TitleBar";
import { startRecognitionAttentionSync } from "@/components/layout/recognitionAttentionSync";
import { startTaskbarProgressSync } from "@/components/layout/taskbarProgressSync";
import { useContextMenuPolicy } from "@/components/layout/useContextMenuPolicy";
import { useKeyboardShortcuts } from "@/components/layout/useKeyboardShortcuts";
import { useNativeMenuActions } from "@/components/layout/useNativeMenuActions";
import { useQuitGuard } from "@/components/layout/useQuitGuard";
import { useSubtitlesWindow } from "@/components/layout/useSubtitlesWindow";
import { startWindowTitleSync } from "@/components/layout/windowTitleSync";
import { PreviewPane } from "@/components/preview/PreviewPane";
import { RecognizeSpeechDialog } from "@/components/speech/RecognizeSpeechDialog";
import { SaveSubtitlesDialog } from "@/components/speech/SaveSubtitlesDialog";
import { ExportOrderDialog } from "@/components/timeline/ExportOrderDialog";
import { SegmentRenameDialog } from "@/components/timeline/SegmentRenameDialog";
import { TimelinePanel } from "@/components/timeline/TimelinePanel";
import { TransportBar } from "@/components/transport/TransportBar";
import { TooltipProvider } from "@/components/ui/tooltip";
import { startExportQueueRecovery } from "@/features/export/recovery";
import { startMcpReadBridge } from "@/features/mcpProject";
import { startPageAutosave } from "@/features/recovery/pageController";
import { usePreferenceSync } from "@/features/settings/preferenceSync";
import { useSettingsChangedSync } from "@/features/settings/settingsSync";
import { useSettingsWindowDraftMirror } from "@/features/settings/settingsWindowDraft";
import { useSequencePlaybackStore } from "@/features/sequence";
import { startSpeechEngineSync } from "@/features/speech/store";
import { isSpeechPlatform } from "@/lib/platform";

export function AppShell() {
  useKeyboardShortcuts();
  // The web view opens its context menu only in a text field. A development build keeps it
  // everywhere except on the preview media.
  useContextMenuPolicy();
  // The Open, Save, Save As, Autosaves, Export, Export Frame and Save Subtitles items of the macOS
  // menu run the command that the planner of the key table gives for their actions
  // (`planNativeMenuCommand`), under the same conditions as a key. Save As, Autosaves and Save
  // Subtitles have no key.
  useNativeMenuActions();
  // The subtitle window (ADR 091) sends its jumps and its key presses to this window.
  useSubtitlesWindow();
  // Every close request and every held-back exit request runs the quit decision (ADR 027).
  useQuitGuard();
  // The Settings window is a window of its own. These keep this window on the settings
  // document and the preferences that it writes, and on the name of its unsaved preset
  // draft, which the quit decision reads.
  useSettingsChangedSync();
  usePreferenceSync();
  useSettingsWindowDraftMirror();

  // Rebuild the export queue that the backend still runs after a page reload (ADR 049). It
  // runs once per page. The status views and the quit guard read the restored stores.
  useEffect(() => startExportQueueRecovery(), []);
  // Start the autosave of the page (ADR 089): the session of `start_recovery`, and the entry of
  // the project. The start runs one time, also when StrictMode runs this effect two times, and
  // nothing stops it: only a confirmed quit ends the session. No prompt shows at the start.
  useEffect(() => {
    startPageAutosave();
  }, []);
  // The match of an import into an empty timeline with the autosaves (ADR 089).
  useEffect(() => startMatchPrompt(), []);
  // Mirror the progress of an export or of a speech recognition on the Dock and the task bar (ADR 025,
  // ADR 110).
  useEffect(() => startTaskbarProgressSync(), []);
  // Bounce the Dock icon or flash the task bar button when an export or a speech recognition ends in
  // the background.
  useEffect(() => startExportAttentionSync(), []);
  useEffect(() => startRecognitionAttentionSync(), []);
  // Name the open file, or the project file (ADR 072), in the native window title, which the
  // system shows outside the window.
  useEffect(() => startWindowTitleSync(), []);
  // The state of the speech engines of this window (ADR 085): one read now, and one more at each
  // `speech:engines-changed`. The Recognize Speech dialog reads it. Only macOS and Windows
  // recognize speech (ADR 092), so another platform starts nothing.
  useEffect(() => (isSpeechPlatform() ? startSpeechEngineSync() : undefined), []);
  // Answer the reads of the MCP server (ADR 115), and do the actions and the jobs (ADR 121) that the user
  // allowed at its start. Only this window has the project.
  useEffect(
    () => startMcpReadBridge({ act: runMcpAction, workflow: mcpWorkflowRunners }),
    [],
  );

  const runtimeBrowserDurationSeconds = useSequencePlaybackStore(
    (state) => state.runtimeBrowserDurationSeconds,
  );
  const seekApproximate = useSequencePlaybackStore((state) => state.seekApproximate);
  const previewSlotRef = useRef<HTMLDivElement | null>(null);

  return (
    <TooltipProvider delayDuration={300}>
      <div className="flex h-screen w-screen flex-col overflow-hidden bg-background text-foreground select-none">
        <TitleBar />
        {/*
         * The slot of the preview. It takes the height that the timeline area leaves, and the
         * timeline area measures it to find the largest timeline height. The slot has no
         * minimum of its own, so the minimum of the preview applies.
         */}
        <div ref={previewSlotRef} className="flex flex-1 flex-col">
          <PreviewPane />
        </div>
        <TransportBar />
        <TimelineArea previewRef={previewSlotRef}>
          <TimelinePanel
            runtimeBrowserDurationSeconds={runtimeBrowserDurationSeconds}
            onApproximateSeek={seekApproximate}
          />
        </TimelineArea>
        <StatusBar />
        {/*
         * The one subscription to file drops on the window. The overlay holds the drag state
         * itself, so a drag renders the overlay and not the whole shell.
         */}
        <DropOverlay />
        {/* The one mount of the Rename Segment dialog (ADR 065). The F2 key and the item of the
            segment menu open it through its store. */}
        <SegmentRenameDialog />
        {/* The one mount of the Export Order dialog (ADR 066). Its key and the segment summary
            in the gutter of the track row open it through its store. */}
        <ExportOrderDialog />
        {/* The one mount of the project dialog (ADR 072): the progress of the open of a project,
            the files to locate, and the error of an open. The open step of the quit guard
            drives it through its store. */}
        <ProjectOpenDialog />
        {/* The one mount of the match prompt (ADR 089). It shows the autosaves that use the
            videos of an import into an empty timeline, while no other dialog is open. A quit
            prompt opens above it. */}
        <MatchPromptDialog />
        {/* The one mount of the Autosaves dialog (ADR 089). The item "Autosaves…" of the File
            menus opens it through its controller. A quit prompt opens above it. */}
        <AutosavesDialog />
        {/* The one mount of the Recognize Speech dialog (ADR 085, ADR 091). The item "Recognize
            Speech…" of the menu of a clip opens it through its controller, on macOS and Windows
            only (ADR 092). A quit prompt opens above it. */}
        <RecognizeSpeechDialog />
        {/* The one mount of the Save Subtitles dialog (ADR 091). The item "Save Subtitles…" of
            the File menus and the button of the Recognize Speech dialog open it through its
            controller, on macOS and Windows only (ADR 092). A quit prompt opens above it. */}
        <SaveSubtitlesDialog />
        {/*
         * The one mount of the quit guard dialog. Its portal opens after any dialog that is
         * already open, so it draws above the export dialog and the project dialog.
         */}
        <QuitGuardDialog />
        {/* The one mount of the dialog of a save that failed (ADR 072). The Save action and the
            save prompt of the quit guard report the error through its store. It opens after the
            quit guard dialog, so it draws above it. */}
        <ProjectSaveErrorDialog />
      </div>
    </TooltipProvider>
  );
}
