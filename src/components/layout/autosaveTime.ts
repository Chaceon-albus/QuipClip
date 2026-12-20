/**
 * The time of an autosave entry as the dialogs show it (ADR 089): the question of rule 1 of the
 * open of a project, and the match prompt.
 *
 * The module has no React and no DOM. A test passes the locale and the time zone, so it does not
 * depend on the settings of the computer.
 */

/** The options of `formatAutosaveTime`. */
export interface AutosaveTimeOptions {
  /** The time zone of the text, such as "UTC". The time zone of the computer by default. */
  readonly timeZone?: string;
}

/**
 * The time `writtenAtMs` (milliseconds since the Unix epoch) as a short date and a short time of
 * `locale`, such as "12/20/26, 3:04 PM". The default locale of the runtime applies when `locale`
 * is absent.
 */
export function formatAutosaveTime(
  writtenAtMs: number,
  locale?: string,
  options: AutosaveTimeOptions = {},
): string {
  return new Intl.DateTimeFormat(locale, {
    dateStyle: "short",
    timeStyle: "short",
    ...(options.timeZone === undefined ? {} : { timeZone: options.timeZone }),
  }).format(new Date(writtenAtMs));
}
