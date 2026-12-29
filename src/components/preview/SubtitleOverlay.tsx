import { type CSSProperties, useLayoutEffect, useRef } from "react";
import { fitSubtitlePlate } from "./subtitlePlate";
import { useSubtitleText } from "./subtitleTextStore";

/**
 * The subtitle of the frame on the preview, from the recognition result of the video of the frame
 * (ADR 085, "The subtitle on the preview", and ADR 091).
 *
 * - **The text.** `useSubtitleText` gives the text of the cue of the frame, while the preview
 *   plays and while it is paused, and null with no subtitle. Through that subscription, a frame
 *   renders the component only when the text changes. A render of the pane renders it too.
 * - **Placement.** The text is centred near the bottom of the picture box that the pane passes
 *   (`previewPictureBox`), so it never sits on a bar. It wraps inside the box, and a line feed of
 *   the cue starts a new line. A text too tall for the box is cut at the top.
 * - **Plate.** A translucent plate is behind the text. It is as wide as the longest line, with a
 *   margin at each side (`fitSubtitlePlate`).
 * - **Size.** The picture box is a size container. The size of the text follows the height of that
 *   box, and on a narrow picture its width (`preview-subtitle` in `globals.css`).
 * - **Layers.** The overlay has no z-index. The pane mounts it before the In and Out badges, so
 *   the badges are drawn over it where the two meet, which needs a tall text or a small box: the
 *   badges sit in the top-left corner. The spinner and the notices have a z-index and are drawn
 *   over both.
 *
 * The subtitle takes no pointer events and cannot be selected, and assistive technology does not
 * read it. It comes and goes with its cue, with no animation.
 */
export function SubtitleOverlay({
  pictureBoxStyle,
}: {
  /** The size of the picture box in the frame (`previewPictureBoxStyle`). */
  pictureBoxStyle: CSSProperties;
}) {
  const text = useSubtitleText();
  if (text === null) {
    return null;
  }
  // The outer layer is the content box of the frame, inside its 1px border, and the inner layer is
  // the picture box, centred in it, as in `PreviewBoundaryBadges`.
  return (
    <div
      aria-hidden="true"
      className="pointer-events-none absolute inset-px select-none"
    >
      <div
        className="@container-size absolute inset-0 m-auto flex items-end justify-center overflow-hidden"
        style={pictureBoxStyle}
      >
        <SubtitleText text={text} />
      </div>
    </div>
  );
}

/** The text of the subtitle, and its plate. */
function SubtitleText({ text }: { text: string }) {
  const textRef = useRef<HTMLParagraphElement>(null);

  // A new text can have another width in a paragraph of the same size, so the effect depends on it.
  // It runs before the browser paints the new text.
  useLayoutEffect(() => {
    const paragraph = textRef.current;
    const pictureBox = paragraph?.parentElement;
    if (paragraph === null || pictureBox === null || pictureBox === undefined) {
      return undefined;
    }
    return fitSubtitlePlate(paragraph, pictureBox);
  }, [text]);

  return (
    <p
      ref={textRef}
      className="preview-subtitle text-center wrap-anywhere whitespace-pre-line"
    >
      {text}
    </p>
  );
}
