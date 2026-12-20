/**
 * The text of the match prompt (ADR 089, "The match at an import").
 *
 * The module has no React and no DOM, so the tests need no document. It returns catalog keys and
 * values, and it does not call the i18n runtime. The caller gives the text of the time of an
 * entry (`formatAutosaveTime`).
 */

import { fileNameOfPath } from "@/features/project/paths";
import type { AutosaveMatchedEntry } from "@/features/recovery/autosaveTypes";

/** One catalog message, with its named values. */
export interface MatchPromptMessage {
  readonly key: string;
  readonly values?: Readonly<Record<string, string | number>>;
}

/** What one row of the list shows. */
export interface MatchPromptRowView {
  /** The `<id>` of the entry, which `select` of the prompt takes. */
  readonly id: string;
  /**
   * The name of the project file of the entry, or the message for a project with no file. A name
   * is not a catalog message, so it shows as it is.
   */
  readonly name: { readonly text: string } | { readonly message: MatchPromptMessage };
  /** The line with the time of the entry. */
  readonly savedAt: MatchPromptMessage;
  /** The line with the number of the segments of the entry. */
  readonly segments: MatchPromptMessage;
  /** True for the selected entry. */
  readonly selected: boolean;
}

/** What the match prompt shows. */
export interface MatchPromptView {
  readonly title: MatchPromptMessage;
  readonly intro: MatchPromptMessage;
  /** The accessible name of the list. */
  readonly list: MatchPromptMessage;
  readonly rows: readonly MatchPromptRowView[];
  /** The primary button, which has the default focus. */
  readonly continue: MatchPromptMessage;
  /** The cancel button. */
  readonly notNow: MatchPromptMessage;
}

/**
 * The view of the match prompt for `entries`, the newest first, with `selected` selected.
 *
 * @param formatTime Gives the text of the time of an entry.
 */
export function presentMatchPrompt(
  entries: readonly AutosaveMatchedEntry[],
  selected: string | null,
  formatTime: (writtenAtMs: number) => string,
): MatchPromptView {
  return {
    title: { key: "matchPrompt.title" },
    intro: { key: "matchPrompt.intro" },
    list: { key: "matchPrompt.list" },
    rows: entries.map(({ summary }) => {
      // A project with no file shows the message for no file. Its proposed path is not a file of
      // the project, so its name does not show.
      const file = summary.file;
      return {
        id: summary.id,
        name:
          file === null
            ? { message: { key: "matchPrompt.noFile" } }
            : { text: fileNameOfPath(file) },
        savedAt: {
          key: "matchPrompt.savedAt",
          values: { time: formatTime(summary.writtenAtMs) },
        },
        segments: {
          key: "matchPrompt.segments",
          values: { count: summary.segmentCount },
        },
        selected: summary.id === selected,
      };
    }),
    continue: { key: "matchPrompt.continue" },
    notNow: { key: "matchPrompt.notNow" },
  };
}
