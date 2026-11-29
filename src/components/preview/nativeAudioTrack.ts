/**
 * The audio track of the native element on macOS (ADR 070, "The native preview").
 *
 * In the test of two MP4 files (ADR 070), WKWebView listed in `HTMLMediaElement.audioTracks` the
 * audio tracks of one alternate group of the file, in the order of the file, and a change of
 * `enabled` changed the track that played at once. So when the element lists exactly as many
 * audio tracks as the probe lists audio streams, the preview turns on only the track at the
 * position of the effective stream, and reads the tracks back. Only a read-back that shows exactly
 * that track on gives "follows". A file whose tracks are not one group lists fewer tracks: the
 * preview leaves its element alone, and the result is "doesNotFollow".
 */

import { isFlvProbe } from "@/features/media/audioStream";
import type { ListedAudioStream, MediaProbe } from "@/features/media/types";
import type { PreviewPlatform } from "./decodeFailure";
import type { PreviewPath } from "./previewPath";

/** One entry of `audioTracks`: the part of an `AudioTrack` that the rule uses. */
export interface NativeAudioTrack {
  enabled: boolean;
}

/**
 * The part of an `AudioTrackList` that the rule uses. TypeScript's DOM library does not declare
 * the list, so this narrow view stands in for it.
 */
export interface NativeAudioTrackList {
  readonly length: number;
  readonly [index: number]: NativeAudioTrack | undefined;
  addEventListener(type: "addtrack", listener: () => void): void;
  removeEventListener(type: "addtrack", listener: () => void): void;
}

/** A media element that can have the list. Only WebKit is known to give it. */
interface NativeAudioTrackElement {
  readonly audioTracks?: NativeAudioTrackList | null;
}

/**
 * Whether the element plays the effective stream after the rule ran: "follows" when exactly the
 * track of that stream is on, else "doesNotFollow".
 */
export type NativeAudioTrackResult = "follows" | "doesNotFollow";

/**
 * True when the rule runs for a source: on macOS only, for a native path, and for a source that
 * is not an FLV and has two or more audio streams. Every other source has no submenu, or a
 * MediaSource preview whose windows already map the effective stream, or a web view where the
 * rule was not measured (WebView2), so the preview leaves its element alone.
 */
export function nativeAudioTrackRuleApplies(input: {
  readonly platform: PreviewPlatform;
  readonly pathKind: PreviewPath["kind"];
  readonly probe: Pick<MediaProbe, "audioStreams" | "formatNames">;
}): boolean {
  return (
    input.platform === "macos" &&
    input.pathKind === "native" &&
    !isFlvProbe(input.probe) &&
    (input.probe.audioStreams?.length ?? 0) >= 2
  );
}

/**
 * Turns on only the track of `tracks` at the position of the stream `effectiveIndex` among
 * `streams`, turns off the other tracks, and reads the tracks back. When the list is missing, its
 * length differs from the count of the streams, or the stream is not in `streams`, the position
 * of a track says nothing about its stream, so the call changes nothing and gives
 * "doesNotFollow". When the web view refuses to turn on the chosen track, the call changes
 * nothing else and gives "doesNotFollow", so the track that played still plays.
 */
export function applyEffectiveAudioTrack(
  tracks: NativeAudioTrackList | null | undefined,
  streams: readonly Pick<ListedAudioStream, "index">[],
  effectiveIndex: number | null,
): NativeAudioTrackResult {
  if (tracks === null || tracks === undefined || tracks.length !== streams.length) {
    return "doesNotFollow";
  }
  const rank = streams.findIndex((stream) => stream.index === effectiveIndex);
  const chosen = rank < 0 ? undefined : tracks[rank];
  if (chosen === undefined) {
    return "doesNotFollow";
  }
  // The chosen track goes on first, and the other tracks go off only after it reads back as on,
  // so a refused write never leaves the element with no track on. A write only where the value
  // differs keeps the list from reporting a change that did not happen.
  if (!chosen.enabled) {
    chosen.enabled = true;
  }
  if (!chosen.enabled) {
    return "doesNotFollow";
  }
  for (let position = 0; position < tracks.length; position += 1) {
    const track = tracks[position];
    if (position !== rank && track !== undefined && track.enabled) {
      track.enabled = false;
    }
  }
  // The web view can refuse a change, so the result comes from the tracks, not from the writes.
  for (let position = 0; position < tracks.length; position += 1) {
    if (tracks[position]?.enabled !== (position === rank)) {
      return "doesNotFollow";
    }
  }
  return "follows";
}

/** What `followEffectiveAudioTrack` asks of its caller. */
export interface NativeAudioTrackFollower {
  /**
   * True while the element is still the live element of the pane, with the source and the
   * effective stream that the caller captured. The rule neither writes nor reports otherwise, so
   * a replaced, stalled or retired element is left alone.
   */
  readonly isCurrent: () => boolean;
  /** Gets each result of the rule. */
  readonly onResult: (result: NativeAudioTrackResult) => void;
}

/**
 * Applies the rule to `element` at the setup of each attachment, and again each time its list
 * adds a track, because the list can still be incomplete at the setup. Each run first asks
 * `isCurrent`, and the result goes to `onResult` only while `isCurrent` still holds. The call does
 * not listen to `change` of the list, because the writes of the rule fire it. Returns the cleanup:
 * it removes the listener from the list of this element, and no later event of that list acts.
 */
export function followEffectiveAudioTrack(
  element: object,
  streams: readonly Pick<ListedAudioStream, "index">[],
  effectiveIndex: number | null,
  follower: NativeAudioTrackFollower,
): () => void {
  // The DOM types of TypeScript do not declare the list, so it is read as optional.
  const tracks = (element as NativeAudioTrackElement).audioTracks;
  let stopped = false;
  const apply = () => {
    if (stopped || !follower.isCurrent()) {
      return;
    }
    const result = applyEffectiveAudioTrack(tracks, streams, effectiveIndex);
    if (!stopped && follower.isCurrent()) {
      follower.onResult(result);
    }
  };
  apply();
  if (tracks === null || tracks === undefined) {
    return () => {
      stopped = true;
    };
  }
  tracks.addEventListener("addtrack", apply);
  return () => {
    stopped = true;
    tracks.removeEventListener("addtrack", apply);
  };
}
