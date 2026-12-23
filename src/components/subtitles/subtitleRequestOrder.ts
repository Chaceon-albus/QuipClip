/**
 * The order of the requests of the subtitle window (ADR 095, "The order").
 *
 * An action goes to the main window in one step, and an edit goes in two (`requestClient.ts`). So an
 * Undo could arrive before the edit that the user made first, and it would undo another step.
 *
 * Therefore one queue has each request of the page: a jump, an action, an edit, a deletion, an import
 * and an export. A request that must end before the next one gives a promise. While that promise is
 * open, each later request waits:
 *
 * - After true, the requests that wait run in their order, until one of them gives a promise again.
 * - After false, for example an edit that the main window did not take, they are dropped. The user made
 *   them for a list that has the edit.
 *
 * The arrow keys and the scroll are not requests, so they do not wait.
 *
 * The module has no dependency.
 */

/**
 * Starts one request. It gives null when the next request can run at once. The promise says whether the
 * requests that wait for it run, and it must not reject.
 */
export type SubtitleRequest = () => Promise<boolean> | null;

export interface SubtitleRequestOrder {
  /** Runs `request` now, or after the requests before it. */
  readonly add: (request: SubtitleRequest) => void;
  /** True while a request that gave a promise did not end. */
  readonly isBusy: () => boolean;
}

/** Creates an empty queue. */
export function createSubtitleRequestOrder(): SubtitleRequestOrder {
  let isBusy = false;
  let waiting: SubtitleRequest[] = [];

  const add = (request: SubtitleRequest): void => {
    if (isBusy) {
      waiting.push(request);
      return;
    }
    const end = request();
    if (end === null) {
      return;
    }
    isBusy = true;
    void end.then((goesOn) => {
      isBusy = false;
      const next = waiting;
      waiting = [];
      if (goesOn) {
        next.forEach(add);
      }
    });
  };

  return { add, isBusy: () => isBusy };
}
