/** The picture size of the export for the setup step (ADR 104). `outputSize.ts` has the rules. */

import { useEffect, useMemo } from "react";
import { useStore } from "zustand";
import {
  createOutputSizeReader,
  outputSizeKey,
  type OutputSize,
  type OutputSizeRequest,
} from "@/features/export/outputSize";

const outputSize = createOutputSizeReader();

/**
 * The size that Rust gave for `request`, or null without an answer or when the export writes the size
 * that the page knows. It reads while `active`. An answer also shows while it is not active, so the
 * step keeps its text while the dialog closes. For a file without a revision, it does not: another
 * file can lie at that path at the next opening.
 */
export function useOutputSize(
  active: boolean,
  request: OutputSizeRequest | null,
): OutputSize | null {
  const key = useMemo(
    () => (request === null ? null : outputSizeKey(request)),
    [request],
  );
  const answers = useStore(outputSize.store, (state) => state.answers);
  const followed = active ? request : null;
  useEffect(() => {
    outputSize.follow(followed);
  }, [followed]);
  // The dialog goes away: the read stops.
  useEffect(
    () => () => {
      outputSize.follow(null);
    },
    [],
  );
  return key === null ? null : (answers.get(key) ?? null);
}
