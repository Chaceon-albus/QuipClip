import { SEEK_AIM_SECONDS } from "./store";

/**
 * The position that a seek to a PTS sends to the element, for a PTS whose time on the media
 * timeline is `seconds`. It holds for a time base of 1/133333 or coarser.
 */
export function aimed(seconds: number): number {
  return seconds + SEEK_AIM_SECONDS;
}
