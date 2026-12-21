/**
 * Keeps the results of the model in the Speech tab true to the shown model state (ADR 085).
 *
 * On each change of the store of the engines or of the store of the model, the sync gives the
 * number of the read of the state to the store of the model (`acceptStatusRead`), and drops the
 * result of the last install or removal when the shown model state makes it out of date
 * (`isSpeechModelInstallResultStale`, `isSpeechModelRemovalResultStale`). So it checks a result
 * also when an operation reaches its end and the shown state does not change, as when a read
 * during the operation gave the state that makes the failure at its end out of date.
 *
 * A Zustand store calls its listeners inside `setState`, before React renders the change, so the
 * tab never paints a result with a state that makes it out of date.
 *
 * The module has no React and no DOM dependency, so the tests need neither.
 */

import type { StoreApi } from "zustand/vanilla";
import type { SpeechModelStoreState } from "@/features/speech/model";
import type { SpeechEngineStoreState } from "@/features/speech/store";
import {
  isSpeechModelInstallResultStale,
  isSpeechModelRemovalResultStale,
  shownSpeechModelState,
} from "./speechSectionPresenter";

/**
 * Starts the sync, and checks the results once at once. Returns the function that stops it.
 * StrictMode can start it, stop it and start it again.
 */
export function startSpeechModelResultSync(
  engines: StoreApi<SpeechEngineStoreState>,
  models: StoreApi<SpeechModelStoreState>,
): () => void {
  const check = (): void => {
    const { status, statusRead } = engines.getState();
    models.getState().acceptStatusRead(statusRead);
    // Each step reads the store again: a step can change it, and that change calls this
    // function again before the step returns.
    const shown = shownSpeechModelState(
      status,
      statusRead,
      models.getState().confirmed,
    );
    if (isSpeechModelInstallResultStale(shown, models.getState().install)) {
      models.getState().dismissResult();
    }
    if (isSpeechModelRemovalResultStale(shown, models.getState().removal)) {
      models.getState().dismissRemoval();
    }
  };
  check();
  const stopEngines = engines.subscribe(check);
  const stopModels = models.subscribe(check);
  return () => {
    stopEngines();
    stopModels();
  };
}
