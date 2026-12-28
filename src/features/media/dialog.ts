/**
 * Native file dialog orchestration for media selection.
 *
 * Implements the Open Media flow with dependency injection, cancel handling,
 * error normalization, and single-path import triggers.
 */

import { open as tauriOpen } from "@tauri-apps/plugin-dialog";
import { trackSystemFileDialog } from "@/lib/systemFileDialog";
import { mediaStore } from "./store";
import { ImportMediaError } from "./types";

/**
 * The video file extensions that the file dialogs and a drop take.
 */
export const VIDEO_FILE_EXTENSIONS = [
  "mp4",
  "mov",
  "mkv",
  "webm",
  "m4v",
  "avi",
  "ts",
  "wmv",
  "flv",
] as const;

/** The audio file extensions that the file dialogs and a drop take (ADR 109). */
export const AUDIO_FILE_EXTENSIONS = [
  "m4a",
  "mp3",
  "wav",
  "flac",
  "aac",
  "ogg",
  "opus",
  "wma",
  "mka",
  "aiff",
  "aif",
] as const;

/**
 * The extensions of the files that can become clips: the videos, then the audio files. The probe,
 * and not the extension, decides whether a file is an audio source (ADR 109).
 */
export const MEDIA_FILE_EXTENSIONS = [
  ...VIDEO_FILE_EXTENSIONS,
  ...AUDIO_FILE_EXTENSIONS,
] as const;

/**
 * Reports whether a file path ends in one of `MEDIA_FILE_EXTENSIONS`, in any letter case.
 *
 * This is the same test the file dialog filter applies, so a path that other entry points
 * accept, such as a file dropped on the window, is one the dialog would also show.
 *
 * The test reads the name after the last `/` or `\`, so it accepts a POSIX path and a
 * Windows path. A name whose only dot is its first character, such as `.mp4`, has no
 * extension.
 *
 * @param path An absolute or relative file path.
 */
export function hasMediaFileExtension(path: string): boolean {
  const name = path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1);
  const dot = name.lastIndexOf(".");
  if (dot <= 0) {
    return false;
  }
  const extension = name.slice(dot + 1).toLowerCase();
  return (MEDIA_FILE_EXTENSIONS as readonly string[]).includes(extension);
}

/**
 * Options for configuring `openMediaFileDialog`.
 */
export interface OpenMediaFileDialogOptions {
  /**
   * Localized display label for the file filter in the native dialog.
   */
  filterName: string;
  /**
   * The extensions of the filter, with no dot. Defaults to `MEDIA_FILE_EXTENSIONS`. The Open
   * action adds the extension of a project file (ADR 072).
   */
  extensions?: readonly string[];
  /**
   * File dialog opener function. Defaults to Tauri plugin-dialog `open`.
   */
  openDialog?: typeof tauriOpen;
  /**
   * Import handler, called once for each selected file, in the order of the selection. Defaults
   * to `mediaStore.getState().importPath`. `openPaths` takes its place when it is given.
   */
  importPath?: (path: string) => Promise<unknown>;
  /**
   * Request handler, called once with all the selected files, in the order of the selection.
   * The Open action passes `requestOpen` of the quit guard, so no other request comes between
   * two files of one dialog (ADR 072, "One Open action"). The dialog that adds a file from the
   * export dialog passes `requestMedia` (ADR 024). When it is given, `importPath` is not
   * called.
   */
  openPaths?: (paths: readonly string[]) => Promise<unknown>;
  /**
   * Error reporter function. Defaults to `mediaStore.getState().reportError`.
   */
  reportError?: (error: unknown) => void;
}

/**
 * What the file dialog of `openMediaFileDialog` gave: a dialog that failed, or the chosen paths
 * with the request that `openPaths` started, or null when it started none.
 */
type DialogOutcome =
  | { readonly kind: "failed" }
  | {
      readonly kind: "chosen";
      readonly paths: readonly string[];
      readonly handoff: Promise<unknown> | null;
    };

/**
 * Opens a native file dialog to select one or more video or audio files and imports them (ADR 052,
 * ADR 109).
 *
 * Requirements:
 * - Uses @tauri-apps/plugin-dialog open with multiple: true, directory: false, and a localized
 *   filter label.
 * - Cancel is a strict no-op (returns without modifying store or throwing).
 * - Each selected path calls importPath once, one after another, in the order of the selection.
 * - With openPaths, all the selected paths go to one call of openPaths, in the order of the selection.
 * - Handles dialog rejection without unhandled promises: reports ImportMediaError with code dialogFailed and no detail.
 *
 * @param options Configuration options including required localized filterName.
 */
export async function openMediaFileDialog(
  options: OpenMediaFileDialogOptions,
): Promise<void> {
  const openDialogFn = options.openDialog ?? tauriOpen;
  const importPathFn = options.importPath ?? mediaStore.getState().importPath;
  const reportErrorFn = options.reportError ?? mediaStore.getState().reportError;

  const openPaths = options.openPaths;
  // The page receives no key press and no click while the dialog is open, because it is modal to
  // the window. The macOS application menu still works then, so its command items read the shared
  // count (`isSystemFileDialogOpen`) and do nothing while it is true. Without it, Open Media in
  // the menu would queue a second dialog behind the first one.
  //
  // The dialog counts as open until `openPaths` took the request, so a reader of the count, such
  // as the match prompt (ADR 089), sees the dialog or the flow of the quit guard that the
  // request starts, with no moment between them. The count ends at a Cancel, at an error of the
  // dialog, and when `openPaths` returned: its work goes on after the count.
  const outcome = await trackSystemFileDialog(async (): Promise<DialogOutcome> => {
    let selected: unknown;
    try {
      selected = await openDialogFn({
        multiple: true,
        directory: false,
        filters: [
          {
            name: options.filterName,
            extensions: [...(options.extensions ?? MEDIA_FILE_EXTENSIONS)],
          },
        ],
      });
    } catch {
      return { kind: "failed" };
    }
    // Cancel or empty selection is a strict no-op
    const paths = (Array.isArray(selected) ? selected : [selected]).filter(
      (path): path is string => typeof path === "string" && path.trim().length > 0,
    );
    if (openPaths === undefined || paths.length === 0) {
      return { kind: "chosen", paths, handoff: null };
    }
    try {
      return { kind: "chosen", paths, handoff: openPaths(paths) };
    } catch (error) {
      return {
        kind: "chosen",
        paths,
        handoff: Promise.reject(
          error instanceof Error ? error : new Error(String(error)),
        ),
      };
    }
  });
  if (outcome.kind === "failed") {
    reportErrorFn(
      new ImportMediaError({
        code: "dialogFailed",
      }),
    );
    return;
  }
  if (openPaths !== undefined) {
    if (outcome.handoff !== null) {
      await outcome.handoff;
    }
    return;
  }
  const paths = outcome.paths;
  // One after another, so the files join the sequence in the order of the selection.
  for (const path of paths) {
    await importPathFn(path);
  }
}
