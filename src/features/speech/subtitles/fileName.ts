/**
 * The file name that a save of subtitles suggests in the save dialog of the system (ADR 091, "The
 * names").
 *
 * - Original video: the name of the file of the video, with the extension of the format, `.srt` or
 *   `.json` (`subtitleFileNameFor`).
 * - Edited video: the name that ADR 085 gives (`suggestedSubtitleFileName`): the name of the
 *   project, else the name of the first source, with the extension `.srt`. This form is always
 *   SubRip (ADR 094).
 *
 * The name of the project and the name of the first source are those that Save As proposes for the
 * project (`createProjectSaveStep`): the name of the project file, else the name of the proposed
 * path of a restore (ADR 073), else the name of the file of the source of the first clip. The
 * extension of the name goes, as Save As removes the extension of a source
 * (`projectFileNameFor`), and `.srt` takes its place.
 */

import { fileNameOfPath } from "@/features/project/paths";
import { splitFileName } from "@/lib/fileName";
import type { SubtitleFormat } from "./types";

/** The extension of a file of each format: a dot, and `extension` of the Rust `SubtitleFormat`. */
export const SUBTITLE_FILE_EXTENSIONS: Readonly<Record<SubtitleFormat, string>> = {
  srt: ".srt",
  json: ".json",
};

/**
 * The most characters (code points) of a suggested name that `save_subtitles` takes: the Rust
 * `MAX_SUGGESTED_NAME_CHARS`.
 */
export const MAX_SUGGESTED_NAME_CHARS = 1000;

/**
 * The characters that `save_subtitles` refuses in a suggested name: each control character
 * (`char::is_control` of Rust is the category Cc) and `/`.
 */
const REFUSED_NAME_CHARACTERS = /[\p{Cc}/]/gu;

/** The facts of the stores that the suggested name of the edited video reads. */
export interface SubtitleNameFacts {
  /** The name of the project file, or null for a project with no file. */
  readonly projectFileName: string | null;
  /** The proposed path of a project with no file (ADR 073), or null. */
  readonly proposedPath: string | null;
  /** The name of the file of the source of the first clip, or null with no such source. */
  readonly firstSourceFileName: string | null;
}

/**
 * `fileName` with the extension of `format` in place of its extension (`splitFileName`), with no
 * character that `save_subtitles` refuses. Null when no character is left before the extension, or
 * when the name is longer than `save_subtitles` takes, so the dialog then suggests no name.
 */
export function subtitleFileNameFor(
  fileName: string,
  format: SubtitleFormat,
): string | null {
  const stem = splitFileName(fileName).stem.replace(REFUSED_NAME_CHARACTERS, "");
  if (stem === "") {
    return null;
  }
  const name = `${stem}${SUBTITLE_FILE_EXTENSIONS[format]}`;
  return [...name].length <= MAX_SUGGESTED_NAME_CHARS ? name : null;
}

/**
 * The name that the save dialog of the system suggests for the edited video with the facts `facts`,
 * or null for no name.
 */
export function suggestedSubtitleFileName(facts: SubtitleNameFacts): string | null {
  const name =
    facts.projectFileName ??
    (facts.proposedPath === null ? null : fileNameOfPath(facts.proposedPath)) ??
    facts.firstSourceFileName;
  return name === null ? null : subtitleFileNameFor(name, "srt");
}
