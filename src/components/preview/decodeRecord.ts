/**
 * The record of what the sources of the preview decoded (ADR 039). The pane holds one record for
 * its life. The rules are in `decodeRecovery.ts`.
 */

import {
  NO_DECODE_EVIDENCE,
  provesPartialDecode,
  stepDecodeEvidence,
  type DecodeEvidence,
} from "./decodeRecovery";

export interface DecodeRecord {
  /** Adds a frame callback, or the start of a seek, of `element` to its evidence. */
  readonly note: (
    element: HTMLVideoElement,
    revisionKey: string,
    event: "frame" | "seeking",
  ) => void;
  /** True when `element`, or an element before it, proved that the source decodes in part. */
  readonly decodesInPart: (element: HTMLVideoElement, revisionKey: string) => boolean;
  /**
   * The revision keys of the sources that an element proved to decode in part
   * (`provesPartialDecode`). The audio player adds its sources here too (ADR 109).
   */
  readonly decodedSources: Set<string>;
  /**
   * For each MediaSource FLV source, the reload generation whose element scans for decoder
   * configurations before the window at the place of a decode error (ADR 046, "Failures"). A
   * stall reloads the element at the next seek, and that element asks for the scan.
   */
  readonly rescanGenerations: Map<string, number>;
  /**
   * Starts the record of the sources again. The element on screen keeps its own evidence, which
   * came from the same file.
   */
  readonly restart: () => void;
}

/**
 * Creates the record: what each video element has shown of its source, and the sources that
 * decode in part. A decode error of such a source stops a file that decodes in part
 * (`classifyDecodeFailure`). The record holds for the source, not for one element: the new
 * element of a reload can seek before its own first frame, when the calibration is unavailable,
 * and an error of that seek is a stall too. A new media object, also a new import of the same
 * file, starts the record again.
 */
export function createDecodeRecord(): DecodeRecord {
  const evidence = new WeakMap<HTMLVideoElement, DecodeEvidence>();
  const decodedSources = new Set<string>();
  const rescanGenerations = new Map<string, number>();
  return {
    note: (element, revisionKey, event) => {
      const next = stepDecodeEvidence(
        evidence.get(element) ?? NO_DECODE_EVIDENCE,
        event,
      );
      evidence.set(element, next);
      if (provesPartialDecode(next)) {
        decodedSources.add(revisionKey);
      }
    },
    decodesInPart: (element, revisionKey) =>
      decodedSources.has(revisionKey) ||
      provesPartialDecode(evidence.get(element) ?? NO_DECODE_EVIDENCE),
    decodedSources,
    rescanGenerations,
    restart: () => {
      decodedSources.clear();
      rescanGenerations.clear();
    },
  };
}
