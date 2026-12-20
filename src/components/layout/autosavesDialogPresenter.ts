/**
 * The text of the Autosaves dialog and of its Delete confirm (ADR 089, "The Autosaves dialog").
 *
 * The module has no React and no DOM, so the tests need no document. It returns catalog keys and
 * values, and it does not call the i18n runtime. The caller gives the text of the time of an
 * entry (`formatAutosaveTime`) and the list format of the resolved language, which joins the
 * names of the videos of a row (`createAutosavesListFormat`, ADR 011).
 */

import { fileNameOfPath } from "@/features/project/paths";
import type { AutosaveEntrySummary } from "@/features/recovery/autosaveTypes";
import type { AutosavesDialogContent } from "./autosavesDialogController";

/** One catalog message, with its named values. */
export interface AutosavesMessage {
  readonly key: string;
  readonly values?: Readonly<Record<string, string | number>>;
}

/** What one row of the list shows. */
export interface AutosavesRowView {
  /** The `<id>` of the entry, which `select` of the dialog takes. */
  readonly id: string;
  /**
   * The name of the project file of the entry, or the message for a project with no file. A name
   * is not a catalog message, so it shows as it is.
   */
  readonly name: { readonly text: string } | { readonly message: AutosavesMessage };
  /** The line with the time of the entry. */
  readonly savedAt: AutosavesMessage;
  /** The line with the number of the segments of the entry. */
  readonly segments: AutosavesMessage;
  /** The line with the names of the files of the videos of the entry, or null with no video. */
  readonly sources: AutosavesMessage | null;
  /** True for the selected entry. */
  readonly selected: boolean;
}

/** The body of the dialog. */
export type AutosavesBodyView =
  /** The list runs: the dialog shows a progress bar. */
  | { readonly kind: "loading" }
  /** The autosaves are not available now: the dialog shows only its message. */
  | { readonly kind: "unavailable" }
  /**
   * The list. `incomplete` is the line that says that some autosaves could not be read, or null.
   * The rows are empty when no entry is left to restore.
   */
  | {
      readonly kind: "list";
      readonly rows: readonly AutosavesRowView[];
      readonly incomplete: AutosavesMessage | null;
    };

/** What the Autosaves dialog shows. */
export interface AutosavesDialogView {
  readonly title: AutosavesMessage;
  /** The line under the title. It says what the body shows. */
  readonly message: AutosavesMessage;
  /** The accessible name of the list. */
  readonly list: AutosavesMessage;
  readonly body: AutosavesBodyView;
  /** The primary button. */
  readonly restore: AutosavesMessage;
  /** The discard button. */
  readonly delete: AutosavesMessage;
  /** True while no entry is selected: Restore and Delete are disabled. */
  readonly actionsDisabled: boolean;
  /** The cancel button. */
  readonly close: AutosavesMessage;
}

/** The options of `presentAutosavesDialog` and `presentAutosaveDelete`. */
export interface AutosavesTextOptions {
  /** Gives the text of the time of an entry. */
  readonly formatTime: (writtenAtMs: number) => string;
  /** Joins the names of the videos of a row (`createAutosavesListFormat`). */
  readonly listFormat: Pick<Intl.ListFormat, "format">;
}

/**
 * The list format of the names of the videos of a row, for the resolved language `locale`
 * (ADR 011). It uses the `conjunction` type, as the other lists of the application do: the `unit`
 * type puts no separator between the names in Chinese, and the names of files need one.
 */
export function createAutosavesListFormat(locale: string): Intl.ListFormat {
  return new Intl.ListFormat(locale, { type: "conjunction" });
}

/** The name of an entry: its project file, or the message for a project with no file. */
function nameOf(
  summary: AutosaveEntrySummary,
): { readonly text: string } | { readonly message: AutosavesMessage } {
  // A project with no file shows the message for no file. Its proposed path is not a file of the
  // project, so its name does not show.
  return summary.file === null
    ? { message: { key: "autosaves.noFile" } }
    : { text: fileNameOfPath(summary.file) };
}

/** The row of `summary`. */
function rowOf(
  summary: AutosaveEntrySummary,
  selected: string | null,
  options: AutosavesTextOptions,
): AutosavesRowView {
  const names = summary.sourcePaths.map((path) => fileNameOfPath(path));
  return {
    id: summary.id,
    name: nameOf(summary),
    savedAt: {
      key: "autosaves.savedAt",
      values: { time: options.formatTime(summary.writtenAtMs) },
    },
    segments: {
      key: "autosaves.segments",
      values: { count: summary.segmentCount },
    },
    sources:
      names.length === 0
        ? null
        : {
            key: "autosaves.sources",
            values: { count: names.length, names: options.listFormat.format(names) },
          },
    selected: summary.id === selected,
  };
}

/** The view of the dialog for `content`, with `selected` selected. */
export function presentAutosavesDialog(
  content: AutosavesDialogContent,
  selected: string | null,
  options: AutosavesTextOptions,
): AutosavesDialogView {
  const common = {
    title: { key: "autosaves.title" },
    list: { key: "autosaves.title" },
    restore: { key: "autosaves.restore" },
    delete: { key: "autosaves.delete" },
    close: { key: "common.close" },
  };
  switch (content.kind) {
    case "loading":
      return {
        ...common,
        message: { key: "autosaves.loading" },
        body: { kind: "loading" },
        actionsDisabled: true,
      };
    case "unavailable":
      return {
        ...common,
        message: { key: "autosaves.unavailable" },
        body: { kind: "unavailable" },
        actionsDisabled: true,
      };
    case "list": {
      const rows = content.entries.map((summary) => rowOf(summary, selected, options));
      return {
        ...common,
        message: { key: rows.length === 0 ? "autosaves.empty" : "autosaves.intro" },
        body: {
          kind: "list",
          rows,
          incomplete: content.incomplete ? { key: "autosaves.incomplete" } : null,
        },
        actionsDisabled: !rows.some((row) => row.selected),
      };
    }
  }
}

/** What the Delete confirm shows. */
export interface AutosaveDeleteView {
  readonly title: AutosavesMessage;
  readonly message: AutosavesMessage;
  /** The confirm button. Cancel is `common.cancel`, and it has the default focus. */
  readonly confirm: AutosavesMessage;
}

/** The view of the Delete confirm for `entry`. */
export function presentAutosaveDelete(
  entry: AutosaveEntrySummary,
  options: Pick<AutosavesTextOptions, "formatTime">,
): AutosaveDeleteView {
  const time = options.formatTime(entry.writtenAtMs);
  return {
    title: { key: "autosaves.deleteConfirm.title" },
    message:
      entry.file === null
        ? { key: "autosaves.deleteConfirm.noFile", values: { time } }
        : {
            key: "autosaves.deleteConfirm.file",
            values: { name: fileNameOfPath(entry.file), time },
          },
    confirm: { key: "autosaves.deleteConfirm.confirm" },
  };
}
