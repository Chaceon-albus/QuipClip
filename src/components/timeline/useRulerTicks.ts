import { useMemo } from "react";
import type { TimecodeDisplay } from "@/lib/timecode";
import { countRulerEdgeAnchors, type RulerEdgeAnchorCounts } from "./rulerLabel";
import {
  calculateRulerScale,
  generateRulerTicks,
  type RulerTick,
} from "./timelineMarkers";

export interface RulerTicksInput {
  readonly totalDurationSeconds: number | null;
  readonly laneWidthPx: number;
  /** The timecode format of the labels (ADR 028). The value must be memoized. */
  readonly timecodeDisplay: TimecodeDisplay;
}

export interface RulerTicks {
  readonly rulerTicks: readonly RulerTick[];
  /** The seconds between two minor ticks, or null for no minor ticks. */
  readonly minorSeconds: number | null;
  /** The labels near the two ends of the lane that anchor inside it. */
  readonly rulerEdgeAnchors: RulerEdgeAnchorCounts;
}

/** The ticks and the labels of the ruler, for the props of TimelineRuler. */
export function useRulerTicks({
  totalDurationSeconds,
  laneWidthPx,
  timecodeDisplay,
}: RulerTicksInput): RulerTicks {
  const rulerScale = useMemo(
    () => calculateRulerScale(totalDurationSeconds, laneWidthPx, timecodeDisplay),
    [totalDurationSeconds, laneWidthPx, timecodeDisplay],
  );
  // The scale is a new object for every lane width. Its fields are numbers and strings, so
  // the ticks are generated again only when the step changes.
  const majorUnit = rulerScale?.major.unit ?? null;
  const majorValue = rulerScale?.major.value ?? null;
  const minorSeconds = rulerScale?.minorSeconds ?? null;

  const rulerTicks = useMemo(
    () =>
      majorUnit === null || majorValue === null
        ? []
        : generateRulerTicks(totalDurationSeconds, timecodeDisplay, {
            unit: majorUnit,
            value: majorValue,
          }),
    [totalDurationSeconds, timecodeDisplay, majorUnit, majorValue],
  );

  const rulerEdgeAnchors = useMemo(
    () => countRulerEdgeAnchors(rulerTicks, laneWidthPx),
    [rulerTicks, laneWidthPx],
  );

  return { rulerTicks, minorSeconds, rulerEdgeAnchors };
}
