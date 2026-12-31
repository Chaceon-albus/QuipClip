import { useCallback, useRef, type RefObject } from "react";
import { scrubAudioController } from "@/features/playback";
import {
  previewElementVolume,
  previewMutePreferenceStore,
} from "@/features/settings/previewMutePreference";

/**
 * Returns the ref callback of the hidden scrub audio element. It registers and unregisters the
 * element with exact ownership (ADR 019), and it keeps `scrubAudioRef` on the element, so the
 * volume reaches it.
 *
 * The callback identity is stable for the life of the component. The closure holds the element
 * it attached, and the controller's own `attached !== element` guard rejects a detach for an
 * element it does not hold.
 */
export function useScrubAudioRef(
  scrubAudioRef: RefObject<HTMLAudioElement | null>,
): (element: HTMLAudioElement | null) => void {
  const scrubOwnerRef = useRef<((element: HTMLAudioElement | null) => void) | null>(
    null,
  );

  return useCallback(
    (element: HTMLAudioElement | null) => {
      scrubOwnerRef.current ??= (() => {
        let ownedElement: HTMLAudioElement | null = null;
        return (node: HTMLAudioElement | null) => {
          if (node) {
            ownedElement = node;
            scrubAudioRef.current = node;
            node.volume = previewElementVolume(
              previewMutePreferenceStore.getState().volumePercent,
            );
            scrubAudioController.attach(node);
          } else {
            const elToDetach = ownedElement;
            ownedElement = null;
            if (scrubAudioRef.current === elToDetach) {
              scrubAudioRef.current = null;
            }
            if (elToDetach) {
              scrubAudioController.detach(elToDetach);
            }
          }
        };
      })();
      scrubOwnerRef.current(element);
    },
    [scrubAudioRef],
  );
}
