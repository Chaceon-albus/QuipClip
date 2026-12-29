/**
 * The width of the plate behind the subtitle on the preview (`preview-subtitle` in `globals.css`,
 * ADR 085).
 *
 * When the browser wraps a long line, the paragraph can be wider than its longest line, and CSS has
 * no width for that line. So this module measures the lines and writes the width in a custom
 * property of the paragraph. The plate is a pseudo-element out of the flow, so the width never
 * changes the line breaks.
 */

/** The custom property that holds the width of the longest line. */
export const SUBTITLE_TEXT_WIDTH_PROPERTY = "--subtitle-text-width";

/** Writes the width of the longest line of `paragraph`. */
function writeTextWidth(paragraph: HTMLElement): void {
  const range = document.createRange();
  range.selectNodeContents(paragraph);
  const { width } = range.getBoundingClientRect();
  paragraph.style.setProperty(SUBTITLE_TEXT_WIDTH_PROPERTY, `${String(width)}px`);
}

/**
 * Fits the plate to the text of `paragraph` now, and after each change of the size of the paragraph
 * or of `pictureBox`, as when the user resizes the window. Returns the function that stops this.
 *
 * The font size follows the picture box. A small change of that box can change the width of the text
 * and leave the size of the paragraph as it is, so the function observes the two.
 *
 * A new text can leave the two sizes as they are, so the caller calls this again for each text.
 */
export function fitSubtitlePlate(
  paragraph: HTMLElement,
  pictureBox: HTMLElement,
): () => void {
  writeTextWidth(paragraph);
  const observer = new ResizeObserver(() => {
    writeTextWidth(paragraph);
  });
  observer.observe(paragraph);
  observer.observe(pictureBox);
  return () => {
    observer.disconnect();
  };
}
