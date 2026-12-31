import type { TimelineStoreState } from "@/features/timeline";

/**
 * Selects the axis of a sequence of several clips, or null (ADR 052). One clip reads its own
 * probe, so the panel does not render again for each edit that builds the axis again.
 */
export const selectSequenceAxis = (state: TimelineStoreState) =>
  state.clips.length > 1 ? state.virtual : null;
