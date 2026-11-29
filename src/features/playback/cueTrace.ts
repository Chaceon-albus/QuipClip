/**
 * The page side of the trace of the frame step cue (ADR 077).
 *
 * The cue and its owners report events here: a turn-off with its reason, a turn-on, the end of
 * the PCM of a window, a request that found no PCM, a change of the state of the audio output,
 * and a change of the visibility of the page. The backend writes each event as one line of a
 * small file in the log directory of the application. A report never waits and never fails its
 * caller, so the trace cannot change the preview.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";

/** A value of a field of an event. */
export type CueTraceValue = string | number | boolean | null;

/** The fields of an event, besides its name. */
export type CueTraceFields = Readonly<Record<string, CueTraceValue>>;

/** Reports one event of the cue. */
export type CueTrace = (event: string, fields?: CueTraceFields) => void;

/** The longest text of one field, so an event stays below the limit of the backend. */
export const CUE_TRACE_TEXT_LIMIT = 300;

/**
 * A finite number with at most 3 decimal places, the end of a long text, or the value as it is.
 * The cut never leaves half of a surrogate pair, which the JSON reader of the backend refuses.
 */
function compact(value: CueTraceValue): CueTraceValue {
  if (typeof value === "number") {
    return Number.isFinite(value) ? Math.round(value * 1000) / 1000 : null;
  }
  if (typeof value === "string" && value.length > CUE_TRACE_TEXT_LIMIT) {
    const end = value.slice(value.length - CUE_TRACE_TEXT_LIMIT);
    const first = end.charCodeAt(0);
    return first >= 0xdc00 && first <= 0xdfff ? end.slice(1) : end;
  }
  return value;
}

/**
 * Creates the function that sends an event to the backend. `invoke` replaces the Tauri call in
 * a test.
 */
export function createCueTrace(invoke?: InvokeFn): CueTrace {
  // The backend writes each event when it arrives, and two events of one task can arrive in
  // either order. `seq` gives the order in which the page sent them.
  let sequence = 0;
  return (event, fields = {}) => {
    sequence++;
    const sent: Record<string, CueTraceValue> = { event, seq: sequence };
    for (const [key, value] of Object.entries(fields)) {
      if (key !== "event" && key !== "seq") {
        sent[key] = compact(value);
      }
    }
    try {
      invokeCommand<void>(
        BACKEND_COMMANDS.RECORD_CUE_TRACE,
        { event: sent },
        invoke,
      ).catch(() => undefined);
    } catch {
      // The trace never stops its caller.
    }
  };
}

/** The trace of the application. */
export const cueTrace: CueTrace = createCueTrace();

/** The name of a file without its directory, so the trace names a source without its path. */
export function fileNameOf(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] ?? path;
}
