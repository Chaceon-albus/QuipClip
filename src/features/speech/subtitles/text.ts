/**
 * The clean text of a subtitle: rule 1 of "The cues of the two formats" of ADR 094. The main window
 * applies it to the text of an edit (ADR 095).
 *
 * 1. Each tab becomes a space.
 * 2. Each other control character that is not a line feed goes (the general category `Cc`).
 * 3. The white space at the two ends of each line goes. White space is the Unicode property
 *    `White_Space`, which is the set of `str::trim` of Rust. `String.prototype.trim` removes another
 *    set: it also removes U+FEFF.
 * 4. Each empty line goes.
 *
 * `clean_text` in `src-tauri/src/speech/subtitle_file/mod.rs` applies the same rule to a file. The two
 * test files run the shared samples of `subtitleTextCases.json`, so the two rules cannot drift.
 *
 * A text of JavaScript can hold a surrogate without its pair, and a Rust string cannot. Such a
 * surrogate goes in step 2, so Rust can read each clean text.
 *
 * The module has no React, DOM or store dependency.
 */

/**
 * The most characters of the text of a cue that `save_subtitles` takes (ADR 085). A character is one
 * Unicode scalar value, as Rust counts it. `text.test.ts` reads the number of Rust.
 */
export const MAX_CUE_TEXT_CHARACTERS = 1_000;

/**
 * A control character, or a surrogate without its pair. With the `u` flag a paired surrogate is one
 * code point, so `\p{Cs}` matches only one without its pair.
 */
const REMOVED_CHARACTERS = /[\p{Cc}\p{Cs}]/gu;

/** Each character with this property is one UTF-16 code unit. */
const WHITE_SPACE = /^\p{White_Space}$/u;

/** `line` without the white space at its two ends. */
function trimWhiteSpace(line: string): string {
  let start = 0;
  let end = line.length;
  while (start < end && WHITE_SPACE.test(line[start])) {
    start += 1;
  }
  while (end > start && WHITE_SPACE.test(line[end - 1])) {
    end -= 1;
  }
  return line.slice(start, end);
}

/** The clean text of `text`, or an empty text when nothing is left. See the module comment. */
export function cleanSubtitleText(text: string): string {
  return text
    .split("\n")
    .map((line) =>
      trimWhiteSpace(line.replaceAll("\t", " ").replace(REMOVED_CHARACTERS, "")),
    )
    .filter((line) => line !== "")
    .join("\n");
}

/** True when `text` has more characters than `MAX_CUE_TEXT_CHARACTERS`. */
export function isSubtitleTextTooLong(text: string): boolean {
  let characters = 0;
  // The iteration of a string goes by code points.
  for (const _character of text) {
    characters += 1;
    if (characters > MAX_CUE_TEXT_CHARACTERS) {
      return true;
    }
  }
  return false;
}
