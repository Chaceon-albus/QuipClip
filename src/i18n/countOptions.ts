/** The values of a message: a text, or a number. */
export type MessageValues = Readonly<Record<string, string | number>>;

/**
 * The options of `t` for the message values `values`, with `count` in the number format of `language`,
 * such as "100,000" (ADR 011).
 *
 * i18next selects the plural form by the number `count`. The text takes its values from `replace`.
 */
export function countOptions(
  values: MessageValues,
  language: string | undefined,
): Readonly<Record<string, unknown>> {
  const { count } = values;
  return typeof count === "number"
    ? {
        count,
        replace: { ...values, count: new Intl.NumberFormat(language).format(count) },
      }
    : values;
}
