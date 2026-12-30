import { useSyncExternalStore } from "react";

/** Calls `onChange` at each change of the visibility of the page, until the returned function runs. */
export function subscribeToPageVisibility(onChange: () => void): () => void {
  document.addEventListener("visibilitychange", onChange);
  return () => {
    document.removeEventListener("visibilitychange", onChange);
  };
}

/** True while the page is hidden, such as when other windows cover its window or it is minimized. */
export function isPageHidden(): boolean {
  return document.visibilityState === "hidden";
}

/**
 * True while the page is hidden. The component renders again at each change.
 *
 * WebKit still draws a hidden page, but it stops the clock of the CSS transitions. A change that a
 * transition eases then waits at its old value until the page shows again.
 */
export function usePageHidden(): boolean {
  return useSyncExternalStore(subscribeToPageVisibility, isPageHidden, () => false);
}
