/**
 * The root of the subtitle window (ADR 091). `main.tsx` renders it instead of `App` in the window
 * with the label `subtitles`, from the same entry chunk (ADR 032).
 *
 * It is a placeholder: no control opens the subtitle window yet, and this root shows nothing. The
 * view of the list replaces it, and that view also shows the window after its first render.
 */
export function SubtitlesWindowRoot() {
  return null;
}
