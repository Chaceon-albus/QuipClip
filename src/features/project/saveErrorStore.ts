/**
 * The error of the last save that failed (ADR 072, "Menus, keys and permissions"). A save that
 * fails shows a dialog of its own, and that dialog shows the error of this store. The Save action
 * and the save prompt of the quit and of Clear Timeline report into it.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { ProjectSaveError } from "./saveStep";

export interface ProjectSaveErrorState {
  /** The error that the dialog shows, or null while the dialog is closed. */
  readonly error: ProjectSaveError | null;
  /**
   * The number of the errors that `report` got since the store was made. It only increases, also
   * when the user closes the dialog, so a flow that waits can tell that a save failed during its
   * wait (ADR 089, "A quit").
   */
  readonly failures: number;
  /** Shows `error`. An error that shows already gives its place to the new one. */
  readonly report: (error: ProjectSaveError) => void;
  /** Closes the dialog. */
  readonly dismiss: () => void;
}

export type ProjectSaveErrorStore = StoreApi<ProjectSaveErrorState>;

export function createProjectSaveErrorStore(): ProjectSaveErrorStore {
  return createStore<ProjectSaveErrorState>()((set) => ({
    error: null,
    failures: 0,
    report: (error) => {
      set((state) => ({ error, failures: state.failures + 1 }));
    },
    dismiss: () => {
      set({ error: null });
    },
  }));
}

/** The save error of this page. `ProjectSaveErrorDialog` shows it. */
export const projectSaveErrorStore: ProjectSaveErrorStore =
  createProjectSaveErrorStore();

/** React hook for the production save error store. */
export function useProjectSaveErrorStore<T>(
  selector: (state: ProjectSaveErrorState) => T,
): T {
  return useStore(projectSaveErrorStore, selector);
}
