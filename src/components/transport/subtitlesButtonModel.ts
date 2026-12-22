/**
 * The Subtitles button of the transport bar (ADR 091): whether it shows, whether it is enabled,
 * and the reason of its tooltip. The functions return values, and do not call the i18n runtime
 * (ADR 011).
 */

/** What the Subtitles button shows. */
export interface SubtitlesButtonView {
  /** True on macOS. The other targets recognize no speech, so they have no button. */
  readonly shown: boolean;
  /** True while a source of a clip on the timeline has a result with a cue. */
  readonly enabled: boolean;
  /** The reason of the disabled button, or null while the button is enabled. */
  readonly reasonKey: "transport.subtitlesButton.noSubtitles" | null;
}

/**
 * The button on the platform of `isMac`, while the timeline has `subtitledVideoCount` videos that
 * have a result with a cue.
 */
export function presentSubtitlesButton(
  isMac: boolean,
  subtitledVideoCount: number,
): SubtitlesButtonView {
  const enabled = isMac && subtitledVideoCount > 0;
  return {
    shown: isMac,
    enabled,
    reasonKey: enabled ? null : "transport.subtitlesButton.noSubtitles",
  };
}
