/**
 * The text of a thrown value, for a diagnostic (ADR 011). It never throws. JavaScript can throw a value
 * that has no text, such as an object with no prototype, and the code that reports a failure must not
 * fail then.
 */
export function errorText(error: unknown): string {
  try {
    return String(error instanceof Error ? error.message : error);
  } catch {
    return "The thrown value has no text.";
  }
}
