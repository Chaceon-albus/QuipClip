import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { CircleCheck, TriangleAlert } from "lucide-react";
import { ConfirmDialog } from "@/components/common/ConfirmDialog";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { Notice } from "@/components/common/Notice";
import { ProgressBar } from "@/components/common/ProgressBar";
import { Button } from "@/components/ui/button";
import { useSettingsPanelStore } from "@/features/settings/panelStore";
import { changeSpeechEngine } from "@/features/settings/preferenceSync";
import {
  speechEnginePreferenceStore,
  useSpeechEnginePreference,
} from "@/features/speech/enginePreference";
import {
  speechModelStore,
  useSpeechModelStore,
  type SpeechModelOffer,
} from "@/features/speech/model";
import {
  speechEngineStore,
  useSpeechEngineStore,
  useSpeechEngineSync,
} from "@/features/speech/store";
import type { SpeechEngine } from "@/features/speech/types";
import { getResolvedLanguage } from "@/i18n";
import { stripVerbatimPrefix } from "@/lib/fileName";
import { isMacOS } from "@/lib/platform";
import { isFocusLost } from "./presetDraftGuard";
import {
  isSpeechConfirmationShown,
  isSpeechConfirmEnabled,
  nextSpeechModelAnnouncement,
  presentSpeechEngines,
  presentSpeechModel,
  shownSpeechEngineStatus,
  speechEnginesHintKey,
  speechModelAnnouncementKey,
  type SpeechEngineNameKey,
  type SpeechEngineNoteKey,
  type SpeechEnginesHintKey,
  type SpeechEngineStateKey,
  type SpeechModelInstallMessageKey,
  type SpeechModelPhaseKey,
  type SpeechModelAnnouncementKey,
  type SpeechModelRemoveMessageKey,
  type SpeechModelResultKinds,
  type SpeechModelStateKey,
} from "./speechSectionPresenter";
import { startSpeechModelResultSync } from "./speechModelResultSync";
import { createSpeechStatusRefresh } from "./speechStatusRefresh";
import { formatCacheSize } from "./waveformCachePresenter";

/** The keys that the presenter returns. The catalog test checks each one in both languages. */
type PresentedKey =
  | SpeechModelAnnouncementKey
  | SpeechEnginesHintKey
  | SpeechEngineNameKey
  | SpeechEngineStateKey
  | SpeechEngineNoteKey
  | SpeechModelStateKey
  | SpeechModelPhaseKey
  | SpeechModelInstallMessageKey
  | SpeechModelRemoveMessageKey;

/**
 * A view of `t` for the keys that the presenter returns, which `t` cannot check from a variable
 * of a union type. The literal keys of the tab go to `t` itself, so TypeScript checks them.
 */
type TranslatePresented = (
  key: PresentedKey,
  options?: Record<string, string>,
) => string;

/**
 * The Speech tab of the Settings window (ADR 085): the engines of speech recognition, and the
 * model of Fun-ASR-Nano with its download and its removal. The Settings window shows the tab on
 * macOS and Windows only (ADR 092).
 *
 * The tab mounts the sync of the state of the engines, which reads the state when the tab mounts
 * and again on each `speech:engines-changed`. Rust sends that event when an install of the model
 * ends with success, and when a removal ends with success or fails after it took the lock of the
 * model. The store of the model also asks for a read after each end of an install and of a
 * removal (`createSpeechModelStore`). The tab also mounts the sync of the results, which drops a
 * result that the shown model state makes out of date (`startSpeechModelResultSync`). The
 * Settings window keeps each panel mounted, so the syncs live as long as the window.
 *
 * The event of another copy of QuipClip does not reach this window, so the tab also reads the
 * state when it becomes visible, and when the window gets the focus back while the tab is visible
 * (`createSpeechStatusRefresh`).
 *
 * The tab tells the store of the model whether it shows. When the tab hides, the store gives up
 * a read of the offer that is in flight, and it starts no operation while the tab is hidden. The
 * consent dialog and the removal confirmation close (`isSpeechConfirmationShown`).
 */
export function SpeechSection() {
  useSpeechEngineSync();
  useEffect(() => startSpeechModelResultSync(speechEngineStore, speechModelStore), []);
  const visible = useSettingsPanelStore((state) => state.section === "speech");
  const [refresh] = useState(() =>
    createSpeechStatusRefresh({
      read: () => speechEngineStore.getState().load(),
      visible,
    }),
  );
  useEffect(() => {
    refresh.setVisible(visible);
    speechModelStore.getState().setTabVisible(visible);
  }, [refresh, visible]);
  useEffect(() => {
    // `focus` and `blur` of the window come when the window gets and loses the focus. A focus
    // change between the elements of the page does not reach these listeners.
    const onFocus = () => {
      refresh.focus();
    };
    const onBlur = () => {
      refresh.blur();
    };
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
      refresh.dispose();
    };
  }, [refresh]);
  return (
    <section className="space-y-6">
      <SpeechEnginesField />
      <SpeechModelField visible={visible} />
    </section>
  );
}

/**
 * Stores `engine` as the choice of the user, unless it is the stored value already. A radio
 * button calls it on its change and on its click: a click on the selected radio button changes
 * nothing in the browser, but with `automatic` it still stores its engine (ADR 085). The value
 * is read from the store at the call, so the two calls of one click store it once.
 */
function selectEngine(engine: SpeechEngine): void {
  if (speechEnginePreferenceStore.getState().engine !== engine) {
    changeSpeechEngine(engine);
  }
}

/**
 * One radio button for each engine, with its state. While the choice is `automatic`, the tab
 * selects the engine that QuipClip uses. The radio button of an engine that is not available is
 * disabled, and its state line says why. Windows has one engine, so this part shows only its text
 * there, and whether the read of the state runs or failed (`presentSpeechEngines`).
 */
function SpeechEnginesField() {
  const { t } = useTranslation();
  const translate = t as TranslatePresented;
  const headingId = useId();
  const rowId = useId();
  const engines = useSpeechEngineStore(
    useShallow((state) => ({
      status: state.status,
      statusRead: state.statusRead,
      phase: state.phase,
    })),
  );
  const confirmed = useSpeechModelStore((state) => state.confirmed);
  const choice = useSpeechEnginePreference((state) => state.engine);
  const macOS = isMacOS();
  const view = presentSpeechEngines(
    {
      status: shownSpeechEngineStatus(engines.status, engines.statusRead, confirmed),
      phase: engines.phase,
    },
    choice,
    macOS,
  );

  return (
    <div className="space-y-2">
      <h3 id={headingId} className="font-heading text-sm font-medium">
        {t("settings.speech.section")}
      </h3>
      <p className="text-xs text-muted-foreground">
        {translate(speechEnginesHintKey(macOS))}
      </p>
      {view.kind === "loading" && (
        <p className="text-xs text-muted-foreground">{t("settings.speech.loading")}</p>
      )}
      {view.kind === "failed" && (
        <Notice tone="warning" icon={TriangleAlert} role="alert">
          <p>{t("settings.speech.loadFailed")}</p>
        </Notice>
      )}
      {view.kind === "ready" && (
        <>
          {/* Windows has no row. A screen reader must not find a group with no radio button. */}
          {view.rows.length > 0 && (
            <div
              role="radiogroup"
              aria-labelledby={headingId}
              className="flex flex-col gap-2"
            >
              {view.rows.map((row) => {
                const nameId = `${rowId}-${row.engine}-name`;
                const stateId = `${rowId}-${row.engine}-state`;
                return (
                  <div
                    key={row.engine}
                    className="space-y-2 rounded-md border border-border p-2 has-checked:border-primary"
                  >
                    <label className="flex cursor-pointer items-start gap-2 has-disabled:cursor-default">
                      <input
                        type="radio"
                        name="speech-engine"
                        className="mt-1"
                        value={row.engine}
                        checked={row.selected}
                        disabled={row.disabled}
                        aria-labelledby={nameId}
                        aria-describedby={stateId}
                        onChange={() => {
                          selectEngine(row.engine);
                        }}
                        onClick={() => {
                          selectEngine(row.engine);
                        }}
                      />
                      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                        <span id={nameId} className="font-medium text-foreground">
                          {translate(row.nameKey)}
                        </span>
                        <span id={stateId} className="text-xs text-muted-foreground">
                          {translate(row.stateKey)}
                        </span>
                      </span>
                    </label>
                    {row.detail !== null && (
                      <DiagnosticDetails
                        summary={t("settings.speech.details.show")}
                        openSummary={t("settings.speech.details.hide")}
                        text={row.detail}
                      />
                    )}
                  </div>
                );
              })}
            </div>
          )}
          {view.noteKey !== null && (
            <p className="text-xs text-muted-foreground">{translate(view.noteKey)}</p>
          )}
          {view.loadFailed && (
            <p role="alert" className="text-xs text-warning-text">
              {t("settings.speech.loadFailed")}
            </p>
          )}
        </>
      )}
    </div>
  );
}

/**
 * The model of Fun-ASR-Nano: its state, Download Model… with its consent dialog, the progress and
 * the result of the install, and Remove Model… with its confirmation. See `presentSpeechModel`.
 */
function SpeechModelField({ visible }: { visible: boolean }) {
  const { t, i18n } = useTranslation();
  const translate = t as TranslatePresented;
  const locale = getResolvedLanguage(i18n);
  const engines = useSpeechEngineStore(
    useShallow((state) => ({ status: state.status, statusRead: state.statusRead })),
  );
  const model = useSpeechModelStore(
    useShallow((state) => ({
      offer: state.offer,
      install: state.install,
      removal: state.removal,
      confirmed: state.confirmed,
    })),
  );
  // The state that an operation of this window confirmed wins over a state that a read asked
  // before that operation ended gave (`shownSpeechModelState`).
  // The sync of the results has dropped each result that this state makes out of date
  // (`startSpeechModelResultSync`).
  const shown = shownSpeechEngineStatus(
    engines.status,
    engines.statusRead,
    model.confirmed,
  );
  const view = presentSpeechModel(shown, model, locale);

  // The consent dialog stays mounted, so it can close with its animation and return the focus.
  // `consentOffer` is the offer that the dialog shows, which is the offer that Download starts.
  const [consentOpen, setConsentOpen] = useState(false);
  const [consentOffer, setConsentOffer] = useState<SpeechModelOffer | null>(null);
  // The download can stop being offered while the dialog is open: a new state of the engines can
  // say that the model is available, as the read when the window gets the focus back can after
  // another copy of QuipClip installed it. The tab can also hide, as when the main window asks
  // for another tab. The dialog then closes, so Download never starts an install that the tab
  // does not offer or show. The store also starts nothing while the tab is hidden.
  if (consentOpen && !isSpeechConfirmationShown(visible, view.download !== null)) {
    setConsentOpen(false);
  }
  const [removeOpen, setRemoveOpen] = useState(false);
  if (removeOpen && !isSpeechConfirmationShown(visible, view.remove !== null)) {
    setRemoveOpen(false);
  }

  const openConsent = async () => {
    // The offer is read at each click, and nothing is downloaded before the user agrees. A read
    // that a removal or a hidden tab superseded resolves null and opens no dialog.
    const offer = await speechModelStore.getState().loadOffer();
    if (offer !== null) {
      setConsentOffer(offer);
      setConsentOpen(true);
    }
  };
  // Radix keeps a closed dialog mounted, with its buttons, while it animates the close. So the
  // confirm action of each dialog is disabled while the dialog is closed, and each handler checks
  // it again (`isSpeechConfirmEnabled`). Try Again has its own handler.
  const downloadEnabled = isSpeechConfirmEnabled(consentOpen, consentOffer !== null);
  const confirmDownload = () => {
    if (downloadEnabled) {
      speechModelStore.getState().startInstall();
    }
  };
  const retry = () => {
    speechModelStore.getState().startInstall();
  };
  const removeEnabled = isSpeechConfirmEnabled(
    removeOpen,
    view.remove !== null && !view.remove.disabled,
  );
  const confirmRemove = () => {
    if (removeEnabled) {
      void speechModelStore.getState().removeModel();
    }
  };

  // A screen reader hears how an install or a removal ended. A failure has a notice with the
  // alert role. The region exists before its text changes, so a screen reader speaks the change.
  // The tab keeps the key, and translates it when it renders, so the text follows the language.
  // A new operation clears it, so a second install that ends the same way is spoken again, and
  // a result that the tab dropped as out of date takes its text away
  // (`speechModelAnnouncementKey`).
  const installKind = view.install.kind;
  const removalKind = view.removal.kind;
  const [seenKinds, setSeenKinds] = useState<SpeechModelResultKinds>({
    install: installKind,
    removal: removalKind,
  });
  const [announced, setAnnounced] = useState<SpeechModelAnnouncementKey | null>(null);
  if (installKind !== seenKinds.install || removalKind !== seenKinds.removal) {
    const kinds = { install: installKind, removal: removalKind };
    setSeenKinds(kinds);
    setAnnounced(nextSpeechModelAnnouncement(seenKinds, kinds, announced));
  }
  const announcementKey = speechModelAnnouncementKey(announced, {
    install: installKind,
    removal: removalKind,
  });

  // When the tab removes or disables the control that had the focus, the focus moves to the next
  // control of the model, unless the user moved it elsewhere. The dialogs return the focus
  // themselves when they close (`confirmFocus`, `fallbackFocus`).
  const downloadRef = useRef<HTMLButtonElement>(null);
  const removeRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const installProgressRef = useRef<HTMLParagraphElement>(null);
  const retryRef = useRef<HTMLButtonElement>(null);
  const removalProgressRef = useRef<HTMLParagraphElement>(null);
  const resultRef = useRef<HTMLDivElement>(null);
  const focusTarget = useCallback((): HTMLElement | null => {
    for (const element of [
      cancelRef.current,
      installProgressRef.current,
      retryRef.current,
      downloadRef.current,
      removeRef.current,
      removalProgressRef.current,
      resultRef.current,
    ]) {
      if (
        element !== null &&
        !(element instanceof HTMLButtonElement && element.disabled)
      ) {
        return element;
      }
    }
    return null;
  }, []);
  const controls = [
    installKind,
    view.install.kind === "running" ? `cancel:${view.install.cancelable}` : "-",
    removalKind,
    view.download === null ? "-" : `download:${view.download.disabled}`,
    view.remove === null ? "-" : `remove:${view.remove.disabled}`,
  ].join("|");
  const focusedControls = useRef(controls);
  useEffect(() => {
    if (focusedControls.current === controls) {
      return;
    }
    focusedControls.current = controls;
    if (isFocusLost(document.activeElement)) {
      focusTarget()?.focus();
    }
  }, [controls, focusTarget]);

  const install = view.install;
  const removal = view.removal;
  const dialogOffer = consentOffer;
  const boxShown =
    view.stateKey !== null || install.kind !== "none" || removal.kind !== "none";

  return (
    <div className="space-y-2">
      <h3 className="font-heading text-sm font-medium">
        {t("settings.speechModel.section")}
      </h3>
      <p className="text-xs text-muted-foreground">{t("settings.speechModel.hint")}</p>
      {boxShown && (
        <div className="space-y-2 rounded-lg border border-border bg-muted/30 p-3 text-xs">
          {view.stateKey !== null && (
            <p className="font-medium">{translate(view.stateKey)}</p>
          )}

          {install.kind === "running" && (
            <div className="space-y-1.5 text-muted-foreground">
              <div className="flex items-center gap-2">
                {/* Takes the focus when Cancel Download goes away in the install step. */}
                <p
                  ref={installProgressRef}
                  tabIndex={-1}
                  className="min-w-0 flex-1 outline-none"
                >
                  {translate(install.phaseKey, install.values)}
                </p>
                {/* Stays enabled after the click, so it keeps the focus. A second click
                    changes nothing: the store sends one cancel. The install step has no
                    Cancel Download, because Rust no longer reads the cancel then. */}
                {install.cancelable && (
                  <Button
                    ref={cancelRef}
                    variant="outline"
                    size="sm"
                    onClick={() => {
                      speechModelStore.getState().cancelInstall();
                    }}
                  >
                    {install.cancelRequested
                      ? t("settings.speechModel.canceling")
                      : t("settings.speechModel.cancel")}
                  </Button>
                )}
              </div>
              <ProgressBar
                value={install.percent}
                size="sm"
                aria-label={t("settings.speechModel.progress")}
              />
            </div>
          )}
          {install.kind === "installed" && (
            <Notice ref={resultRef} tabIndex={-1} tone="success" icon={CircleCheck}>
              <p>{t("settings.speechModel.installed")}</p>
            </Notice>
          )}
          {install.kind === "canceled" && (
            <p className="text-muted-foreground">
              {t("settings.speechModel.canceled")}
            </p>
          )}
          {install.kind === "failed" && (
            <>
              <Notice
                ref={resultRef}
                tabIndex={-1}
                tone="warning"
                icon={TriangleAlert}
                role="alert"
              >
                <div className="min-w-0 flex-1 space-y-1.5">
                  {install.headingKey !== null && <p>{t(install.headingKey)}</p>}
                  <p>{translate(install.messageKey)}</p>
                  {install.retry && (
                    <Button ref={retryRef} variant="outline" size="sm" onClick={retry}>
                      {t("settings.speechModel.retry")}
                    </Button>
                  )}
                </div>
              </Notice>
              {install.detail !== null && (
                <DiagnosticDetails
                  summary={t("settings.speechModel.details.show")}
                  openSummary={t("settings.speechModel.details.hide")}
                  text={install.detail}
                />
              )}
            </>
          )}

          {view.offerError !== null && (
            <>
              <Notice tone="warning" icon={TriangleAlert} role="alert">
                <div className="min-w-0 flex-1 space-y-1.5">
                  <p>{t("settings.speechModel.offerFailed")}</p>
                  <p>{translate(view.offerError.messageKey)}</p>
                </div>
              </Notice>
              {view.offerError.detail !== null && (
                <DiagnosticDetails
                  summary={t("settings.speechModel.details.show")}
                  openSummary={t("settings.speechModel.details.hide")}
                  text={view.offerError.detail}
                />
              )}
            </>
          )}

          {removal.kind === "running" && (
            // Takes the focus after the confirmation, while both buttons are disabled.
            <p
              ref={removalProgressRef}
              tabIndex={-1}
              className="text-muted-foreground outline-none"
            >
              {t("settings.speechModel.removing")}
            </p>
          )}
          {removal.kind === "failed" && (
            <>
              <Notice tone="warning" icon={TriangleAlert} role="alert">
                <div className="min-w-0 flex-1 space-y-1.5">
                  <p>{t("settings.speechModel.removeFailed")}</p>
                  <p>{translate(removal.messageKey)}</p>
                </div>
              </Notice>
              {removal.detail !== null && (
                <DiagnosticDetails
                  summary={t("settings.speechModel.details.show")}
                  openSummary={t("settings.speechModel.details.hide")}
                  text={removal.detail}
                />
              )}
            </>
          )}

          {(view.download !== null || view.remove !== null) && (
            <div className="flex flex-wrap gap-2">
              {view.download !== null && (
                <Button
                  ref={downloadRef}
                  variant="outline"
                  size="sm"
                  disabled={view.download.disabled}
                  onClick={() => {
                    void openConsent();
                  }}
                >
                  {t("settings.speechModel.download")}
                </Button>
              )}
              {view.remove !== null && (
                <Button
                  ref={removeRef}
                  variant="outline"
                  size="sm"
                  disabled={view.remove.disabled}
                  onClick={() => {
                    setRemoveOpen(true);
                  }}
                >
                  {t("settings.speechModel.remove")}
                </Button>
              )}
            </div>
          )}
        </div>
      )}
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {announcementKey === null ? "" : translate(announcementKey)}
      </span>

      <ConfirmDialog
        open={consentOpen}
        onOpenChange={setConsentOpen}
        title={t("settings.speechModel.dialog.title")}
        description={
          dialogOffer === null ? null : (
            <ConsentText offer={dialogOffer} locale={locale} />
          )
        }
        confirmLabel={t("settings.speechModel.dialog.confirm")}
        cancelLabel={t("common.cancel")}
        confirmDisabled={!downloadEnabled}
        onConfirm={confirmDownload}
        // The progress takes the place of Download Model…, so its Cancel takes the focus, or the
        // progress text when the install has no Cancel. A start that Rust refuses at once has
        // ended before the dialog closes, and the control of its result takes the focus then.
        confirmFocus={() => cancelRef.current ?? installProgressRef.current}
        fallbackFocus={focusTarget}
      />
      <ConfirmDialog
        open={removeOpen}
        onOpenChange={setRemoveOpen}
        destructive
        title={t("settings.speechModel.removeDialog.title")}
        description={<p>{t("settings.speechModel.removeDialog.body")}</p>}
        confirmLabel={t("settings.speechModel.removeDialog.confirm")}
        cancelLabel={t("common.cancel")}
        confirmDisabled={!removeEnabled}
        onConfirm={confirmRemove}
        confirmFocus={() => removalProgressRef.current}
        fallbackFocus={focusTarget}
      />
    </div>
  );
}

/**
 * What the consent dialog says (ADR 085): the model name, the authors, the folder, that the
 * install replaces the model files in it, the hosts, the download size, and the licence with the
 * URL of its text. The folder, the hosts and the URL are
 * text that the user can select and copy. The dialog has no link: the opener plugin is not
 * registered (ADR 029).
 *
 * With the whole text, the dialog can be taller than the smallest Settings window (640 × 480,
 * `MIN_INNER_SIZE` in `settings_window.rs`), so the height of the text is bound and the text
 * scrolls: the title and the buttons of the dialog stay visible. The bound leaves 12rem for the
 * title, the buttons, the padding of the dialog and a margin. `tabIndex` lets a keyboard user
 * scroll the text.
 */
function ConsentText({ offer, locale }: { offer: SpeechModelOffer; locale: string }) {
  const { t } = useTranslation();
  return (
    <div
      tabIndex={0}
      className="max-h-[calc(100dvh-12rem)] space-y-2 overflow-y-auto focus-ring outline-none"
    >
      <p>
        {t("settings.speechModel.dialog.intro", {
          name: offer.name,
          authors: offer.authors,
        })}
      </p>
      <p className="font-mono break-all text-foreground select-text">
        {stripVerbatimPrefix(offer.directory)}
      </p>
      <p>{t("settings.speechModel.dialog.replaces")}</p>
      <p>{t("settings.speechModel.dialog.hosts")}</p>
      <ul className="font-mono break-all text-foreground select-text">
        {offer.hosts.map((host) => (
          <li key={host}>{host}</li>
        ))}
      </ul>
      <p>
        {t("settings.speechModel.dialog.size", {
          size: formatCacheSize(offer.downloadSize, locale),
        })}
      </p>
      <p>{t("settings.speechModel.dialog.license", { license: offer.license.name })}</p>
      <p>{t("settings.speechModel.dialog.licenseUrl")}</p>
      <p className="font-mono break-all text-foreground select-text">
        {offer.license.url}
      </p>
      <p>{t("settings.speechModel.dialog.close")}</p>
    </div>
  );
}
