import { describe, expect, it } from "vitest";
import {
  SPEECH_MODEL_INSTALL_ERROR_CODES,
  SPEECH_MODEL_INSTALL_PHASES,
  SPEECH_MODEL_REMOVE_ERROR_CODES,
  type SpeechModelInstallState,
  type SpeechModelOffer,
  type SpeechModelOfferState,
  type SpeechModelRemovalState,
} from "@/features/speech/model";
import type { SpeechEnginePhase } from "@/features/speech/store";
import {
  APPLE_SPEECH_REASONS,
  SPEECH_ENGINE_CHOICES,
  SPEECH_ENGINES,
  SPEECH_MODEL_STATES,
  type AppleSpeechReason,
  type SpeechEngineChoice,
  type SpeechEngineStatus,
  type SpeechModelState,
} from "@/features/speech/types";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import { createI18nInstance } from "@/i18n";
import { isMacOSUserAgent } from "@/lib/platform";
import { TEST_MACOS, TEST_WINDOWS } from "@/lib/platformTestSupport";
import {
  isSpeechConfirmationShown,
  isSpeechConfirmEnabled,
  isSpeechModelInstallResultStale,
  isSpeechModelRemovalResultStale,
  nextSpeechModelAnnouncement,
  presentSpeechEngines,
  presentSpeechModel,
  selectedSpeechEngine,
  shownSpeechEngineStatus,
  shownSpeechModelState,
  speechEnginesHintKey,
  speechModelAnnouncementKey,
  type SpeechEngineRow,
  type SpeechModelResultKinds,
  type SpeechModelView,
} from "./speechSectionPresenter";

/** The message of `key` in `catalog`, or undefined. */
function messageAt(catalog: object, key: string): unknown {
  return key
    .split(".")
    .reduce<unknown>(
      (node, part) =>
        typeof node === "object" && node !== null
          ? (node as Record<string, unknown>)[part]
          : undefined,
      catalog,
    );
}

const LOCALES = [
  { language: "zh", locale: "zh-CN", supported: true, installed: true },
  { language: "en", locale: "en-US", supported: true, installed: false },
  { language: "ja", locale: "ja-JP", supported: false, installed: false },
] as const;

/** A state of the engines: `appleSpeech` available or with `reason`, and the model state. */
function status(
  apple: AppleSpeechReason | "available",
  model: SpeechModelState,
  detail?: string,
): SpeechEngineStatus {
  return {
    appleSpeech:
      apple === "available"
        ? { available: true, locales: LOCALES }
        : {
            available: false,
            reason: apple,
            ...(detail === undefined ? {} : { detail }),
            locales: [],
          },
    funAsrNano: { model },
  };
}

const OFFER: SpeechModelOffer = {
  name: "Fun-ASR-Nano-2512 Q8_0",
  authors: "Tongyi Lab, Alibaba Group",
  license: { name: "FunASR Model License", url: "https://example.test/LICENSE" },
  downloadSize: 100,
  hosts: ["hf-mirror.com", "huggingface.co"],
  directory: "/data/models/fun-asr-nano-2512-q8_0",
};
const READY_OFFER: SpeechModelOfferState = { status: "ready", offer: OFFER };
const IDLE_OFFER: SpeechModelOfferState = { status: "idle" };
const IDLE_INSTALL: SpeechModelInstallState = { status: "idle" };
const IDLE_REMOVAL: SpeechModelRemovalState = { status: "idle" };

function running(
  overrides: Partial<Extract<SpeechModelInstallState, { status: "running" }>> = {},
): SpeechModelInstallState {
  return {
    status: "running",
    phase: null,
    received: null,
    total: null,
    cancelRequested: false,
    ...overrides,
  };
}

function model(
  state: SpeechEngineStatus | null,
  overrides: {
    offer?: SpeechModelOfferState;
    install?: SpeechModelInstallState;
    removal?: SpeechModelRemovalState;
  } = {},
): SpeechModelView {
  return presentSpeechModel(
    state,
    {
      offer: overrides.offer ?? READY_OFFER,
      install: overrides.install ?? IDLE_INSTALL,
      removal: overrides.removal ?? IDLE_REMOVAL,
    },
    "en",
  );
}

/** The input `macOS` of the presenter on each platform that shows the tab. */
const MACOS = isMacOSUserAgent(TEST_MACOS.userAgent);
const WINDOWS = isMacOSUserAgent(TEST_WINDOWS.userAgent);

/** The rows on macOS of a view that must be ready. */
function rows(
  state: SpeechEngineStatus,
  choice: SpeechEngineChoice,
): readonly SpeechEngineRow[] {
  const view = presentSpeechEngines({ status: state, phase: "ready" }, choice, MACOS);
  if (view.kind !== "ready") {
    throw new Error(`not ready: ${view.kind}`);
  }
  return view.rows;
}

describe("the catalogs", () => {
  it("hold every message that the presenter names, in both languages", () => {
    const keys = [
      speechEnginesHintKey(MACOS),
      speechEnginesHintKey(WINDOWS),
      ...SPEECH_ENGINES.map((engine) => `settings.speech.engine.${engine}`),
      "settings.speech.available",
      ...APPLE_SPEECH_REASONS.map((reason) => `settings.speech.reason.${reason}`),
      "settings.speech.reason.modelMissing",
      "settings.speech.reason.modelIncomplete",
      "settings.speech.noEngine",
      ...SPEECH_ENGINES.map((engine) => `settings.speech.fallback.${engine}`),
      ...SPEECH_MODEL_STATES.map((state) => `settings.speechModel.state.${state}`),
      "settings.speechModel.phase.preparing",
      ...SPEECH_MODEL_INSTALL_PHASES.map(
        (phase) => `settings.speechModel.phase.${phase}`,
      ),
      ...[...SPEECH_MODEL_INSTALL_ERROR_CODES, "invalidResponse"].map(
        (code) => `speechModelInstallError.${code}`,
      ),
      ...[...SPEECH_MODEL_REMOVE_ERROR_CODES, "invalidResponse"].map(
        (code) => `speechModelRemoveError.${code}`,
      ),
      // The announcements of the live region (`SpeechModelAnnouncementKey`).
      "settings.speechModel.installed",
      "settings.speechModel.canceled",
      "settings.speechModel.removed",
    ];
    for (const catalog of [en, zhCN]) {
      for (const key of keys) {
        const message = messageAt(catalog, key);
        expect(typeof message === "string" && message.length > 0, key).toBe(true);
      }
    }
  });
});

describe("selectedSpeechEngine", () => {
  it("selects the stored engine, also when it is not available", () => {
    const none = status("macosTooOld", "missing");
    expect(selectedSpeechEngine("appleSpeech", none)).toBe("appleSpeech");
    expect(selectedSpeechEngine("funAsrNano", none)).toBe("funAsrNano");
    expect(selectedSpeechEngine("appleSpeech", null)).toBe("appleSpeech");
  });

  it("selects the engine that QuipClip uses while the choice is automatic", () => {
    expect(selectedSpeechEngine("automatic", status("available", "available"))).toBe(
      "funAsrNano",
    );
    expect(selectedSpeechEngine("automatic", status("available", "missing"))).toBe(
      "appleSpeech",
    );
    expect(selectedSpeechEngine("automatic", status("macosTooOld", "available"))).toBe(
      "funAsrNano",
    );
    expect(
      selectedSpeechEngine("automatic", status("macosTooOld", "incomplete")),
    ).toBeNull();
    expect(selectedSpeechEngine("automatic", null)).toBeNull();
  });
});

describe("speechEnginesHintKey", () => {
  it("asks for an engine on macOS, and names the one engine on Windows (ADR 092)", () => {
    expect(speechEnginesHintKey(MACOS)).toBe("settings.speech.hint");
    expect(speechEnginesHintKey(WINDOWS)).toBe("settings.speech.hintWindows");
    for (const catalog of [en, zhCN]) {
      expect(catalog.settings.speech.hintWindows).toContain(
        catalog.settings.speech.engine.funAsrNano,
      );
    }
  });
});

describe("presentSpeechEngines", () => {
  it.each([TEST_MACOS, TEST_WINDOWS])(
    "says that the state loads, or that the first read failed, on $name",
    ({ userAgent }) => {
      const macOS = isMacOSUserAgent(userAgent);
      const kindOf = (phase: SpeechEnginePhase) =>
        presentSpeechEngines({ status: null, phase }, "automatic", macOS);
      expect(kindOf("idle")).toEqual({ kind: "loading" });
      expect(kindOf("loading")).toEqual({ kind: "loading" });
      expect(kindOf("error")).toEqual({ kind: "failed" });
      expect(kindOf("unsupported")).toEqual({ kind: "failed" });
    },
  );

  it.each([TEST_MACOS, TEST_WINDOWS])(
    "keeps the last state after a read that failed, and says so, on $name",
    ({ userAgent }) => {
      const macOS = isMacOSUserAgent(userAgent);
      const viewOf = (phase: SpeechEnginePhase) =>
        presentSpeechEngines(
          { status: status("available", "available"), phase },
          "automatic",
          macOS,
        );
      expect(viewOf("error")).toMatchObject({ kind: "ready", loadFailed: true });
      expect(viewOf("ready")).toMatchObject({ kind: "ready", loadFailed: false });
    },
  );

  it("gives no row and no note on Windows, for each stored choice and model state (ADR 092)", () => {
    for (const choice of SPEECH_ENGINE_CHOICES) {
      for (const state of SPEECH_MODEL_STATES) {
        expect(
          presentSpeechEngines(
            { status: status("unsupportedTarget", state), phase: "ready" },
            choice,
            WINDOWS,
          ),
          `${choice} ${state}`,
        ).toEqual({ kind: "ready", rows: [], noteKey: null, loadFailed: false });
      }
    }
  });

  it("gives one row for each engine, available and enabled", () => {
    expect(rows(status("available", "available"), "automatic")).toEqual([
      {
        engine: "appleSpeech",
        nameKey: "settings.speech.engine.appleSpeech",
        selected: false,
        disabled: false,
        stateKey: "settings.speech.available",
        detail: null,
      },
      {
        engine: "funAsrNano",
        nameKey: "settings.speech.engine.funAsrNano",
        selected: true,
        disabled: false,
        stateKey: "settings.speech.available",
        detail: null,
      },
    ]);
  });

  it("disables an engine that is not available, and names each reason", () => {
    for (const reason of APPLE_SPEECH_REASONS) {
      const [apple] = rows(status(reason, "available"), "automatic");
      expect(apple).toMatchObject({
        disabled: true,
        selected: false,
        stateKey: `settings.speech.reason.${reason}`,
        detail: null,
      });
    }
    const missing = rows(status("available", "missing"), "automatic")[1];
    expect(missing).toMatchObject({
      disabled: true,
      stateKey: "settings.speech.reason.modelMissing",
    });
    const incomplete = rows(status("available", "incomplete"), "automatic")[1];
    expect(incomplete).toMatchObject({
      disabled: true,
      stateKey: "settings.speech.reason.modelIncomplete",
    });
  });

  it("gives the diagnostic of probeFailed only", () => {
    const [apple] = rows(status("probeFailed", "missing", "spawn failed"), "automatic");
    expect(apple.detail).toBe("spawn failed");
    const [noDetail] = rows(status("probeFailed", "missing"), "automatic");
    expect(noDetail.detail).toBeNull();
  });

  it("selects the effective engine with automatic, and no engine when none is available", () => {
    expect(
      rows(status("available", "missing"), "automatic").map((row) => row.selected),
    ).toEqual([true, false]);
    expect(
      rows(status("macosTooOld", "missing"), "automatic").map((row) => row.selected),
    ).toEqual([false, false]);
  });

  it("selects a stored engine that is not available, and notes the engine in use", () => {
    const view = presentSpeechEngines(
      { status: status("speechUnavailable", "available"), phase: "ready" },
      "appleSpeech",
      MACOS,
    );
    expect(view).toMatchObject({
      kind: "ready",
      noteKey: "settings.speech.fallback.funAsrNano",
    });
    if (view.kind !== "ready") {
      return;
    }
    expect(view.rows.map((row) => [row.selected, row.disabled])).toEqual([
      [true, true],
      [false, false],
    ]);
    const other = presentSpeechEngines(
      { status: status("available", "incomplete"), phase: "ready" },
      "funAsrNano",
      MACOS,
    );
    expect(other).toMatchObject({ noteKey: "settings.speech.fallback.appleSpeech" });
  });

  it("notes when no engine is available, and gives no note otherwise", () => {
    for (const choice of ["automatic", "appleSpeech", "funAsrNano"] as const) {
      expect(
        presentSpeechEngines(
          { status: status("macosTooOld", "missing"), phase: "ready" },
          choice,
          MACOS,
        ),
      ).toMatchObject({ noteKey: "settings.speech.noEngine" });
      expect(
        presentSpeechEngines(
          { status: status("available", "available"), phase: "ready" },
          choice,
          MACOS,
        ),
      ).toMatchObject({ noteKey: null });
    }
    // With automatic, the selected radio button names the engine in use.
    expect(
      presentSpeechEngines(
        { status: status("available", "missing"), phase: "ready" },
        "automatic",
        MACOS,
      ),
    ).toMatchObject({ noteKey: null });
  });
});

describe("presentSpeechModel: the buttons", () => {
  it("shows nothing of the model while the state of the engines is not known", () => {
    expect(model(null)).toEqual({
      stateKey: null,
      download: null,
      remove: null,
      offerError: null,
      install: { kind: "none" },
      removal: { kind: "none" },
    });
  });

  it("offers the download while the model is not available, and the removal of a directory", () => {
    expect(model(status("available", "missing"))).toMatchObject({
      stateKey: "settings.speechModel.state.missing",
      download: { disabled: false },
      remove: null,
    });
    expect(model(status("available", "incomplete"))).toMatchObject({
      stateKey: "settings.speechModel.state.incomplete",
      download: { disabled: false },
      remove: { disabled: false },
    });
    expect(model(status("available", "available"))).toMatchObject({
      stateKey: "settings.speechModel.state.available",
      download: null,
      remove: { disabled: false },
    });
  });

  it("disables Download Model… while the offer loads", () => {
    expect(
      model(status("available", "missing"), { offer: { status: "loading" } }).download,
    ).toEqual({ disabled: true });
  });

  it("puts the progress in the place of both buttons while an install runs", () => {
    const view = model(status("available", "incomplete"), { install: running() });
    expect(view.download).toBeNull();
    expect(view.remove).toBeNull();
    expect(view.install).toEqual({
      kind: "running",
      phaseKey: "settings.speechModel.phase.preparing",
      values: {},
      percent: null,
      cancelable: true,
      cancelRequested: false,
    });
  });

  it("disables Remove Model… and Download Model… while the offer loads", () => {
    const view = model(status("available", "incomplete"), {
      offer: { status: "loading" },
    });
    expect(view.download).toEqual({ disabled: true });
    expect(view.remove).toEqual({ disabled: true });
    expect(
      model(status("available", "available"), { offer: { status: "loading" } }).remove,
    ).toEqual({ disabled: true });
    expect(
      model(status("available", "available"), { offer: READY_OFFER }).remove,
    ).toEqual({
      disabled: false,
    });
  });

  it("disables both buttons while a removal runs", () => {
    const view = model(status("available", "incomplete"), {
      removal: { status: "running" },
    });
    expect(view.download).toEqual({ disabled: true });
    expect(view.remove).toEqual({ disabled: true });
    expect(view.removal).toEqual({ kind: "running" });
  });

  it("shows no Download Model… beside the result of an install that ended with success", () => {
    const view = model(status("available", "missing"), {
      install: { status: "installed" },
    });
    expect(view.install).toEqual({ kind: "installed" });
    expect(view.download).toBeNull();
  });

  it("offers the download again after a cancel", () => {
    const view = model(status("available", "missing"), {
      install: { status: "canceled" },
    });
    expect(view.install).toEqual({ kind: "canceled" });
    expect(view.download).toEqual({ disabled: false });
  });
});

describe("presentSpeechModel: the install", () => {
  it("shows the sizes and the percent of the download", () => {
    const view = model(status("available", "missing"), {
      install: running({
        phase: "download",
        received: 512 * 1024,
        total: 2 * 1024 * 1024,
      }),
    });
    expect(view.install).toEqual({
      kind: "running",
      phaseKey: "settings.speechModel.phase.download",
      values: { received: "512 kB", total: "2 MB" },
      percent: 25,
      cancelable: true,
      cancelRequested: false,
    });
  });

  it("gives the indeterminate bar for a total of 0 and for the install step", () => {
    expect(
      model(status("available", "missing"), {
        install: running({ phase: "download", received: 0, total: 0 }),
      }).install,
    ).toMatchObject({ percent: null });
    expect(
      model(status("available", "missing"), {
        install: running({ phase: "install", cancelRequested: true }),
      }).install,
    ).toEqual({
      kind: "running",
      phaseKey: "settings.speechModel.phase.install",
      values: {},
      percent: null,
      cancelable: false,
      cancelRequested: true,
    });
  });

  it("offers Cancel Download before the install step only", () => {
    for (const phase of [null, "download"] as const) {
      expect(
        model(status("available", "missing"), {
          install: running({ phase, received: 1, total: 2 }),
        }).install,
        String(phase),
      ).toMatchObject({ kind: "running", cancelable: true });
    }
    expect(
      model(status("available", "missing"), { install: running({ phase: "install" }) })
        .install,
    ).toMatchObject({ kind: "running", cancelable: false });
  });

  it("offers Try Again in the place of Download Model… after an error that can pass", () => {
    for (const code of [
      "busy",
      "networkFailed",
      "httpStatus",
      "workDirectoryUnavailable",
      "writeFailed",
      "commandExecutionFailed",
      "invalidResponse",
    ] as const) {
      const view = model(status("available", "missing"), {
        install: { status: "failed", code, detail: "d" },
      });
      expect(view.install, code).toEqual({
        kind: "failed",
        headingKey: "settings.speechModel.failed",
        messageKey: `speechModelInstallError.${code}`,
        detail: "d",
        retry: true,
      });
      expect(view.download, code).toBeNull();
    }
  });

  it("offers no Try Again after an error of the files, but offers the download", () => {
    for (const code of [
      "sizeMismatch",
      "hashMismatch",
      "unsupportedTarget",
      "appDataUnavailable",
      "alreadyInstalled",
    ] as const) {
      const view = model(status("available", "missing"), {
        install: { status: "failed", code, detail: null },
      });
      expect(view.install, code).toMatchObject({ kind: "failed", retry: false });
      expect(view.download, code).toEqual({ disabled: false });
    }
  });

  it("shows the message of alreadyInstalled with no heading, and each other with one", () => {
    expect(
      model(status("available", "missing"), {
        install: { status: "failed", code: "alreadyInstalled", detail: null },
      }).install,
    ).toMatchObject({
      headingKey: null,
      messageKey: "speechModelInstallError.alreadyInstalled",
    });
    for (const code of SPEECH_MODEL_INSTALL_ERROR_CODES.filter(
      (code) => code !== "alreadyInstalled",
    )) {
      expect(
        model(status("available", "missing"), {
          install: { status: "failed", code, detail: null },
        }).install,
        code,
      ).toMatchObject({ headingKey: "settings.speechModel.failed" });
    }
  });

  it("offers no Try Again with no offer, with an available model, or during a removal", () => {
    const failed: SpeechModelInstallState = {
      status: "failed",
      code: "networkFailed",
      detail: null,
    };
    expect(
      model(status("available", "missing"), { install: failed, offer: IDLE_OFFER })
        .install,
    ).toMatchObject({ retry: false });
    expect(
      model(status("available", "available"), { install: failed }).install,
    ).toMatchObject({ retry: false });
    expect(
      model(status("available", "incomplete"), {
        install: failed,
        removal: { status: "running" },
      }).install,
    ).toMatchObject({ retry: false });
    expect(model(null, { install: failed }).install).toMatchObject({ retry: false });
  });

  it("shows the error of a read of the offer, except while an install runs", () => {
    const offer: SpeechModelOfferState = {
      status: "failed",
      code: "appDataUnavailable",
      detail: "no home",
    };
    expect(model(status("available", "missing"), { offer }).offerError).toEqual({
      messageKey: "speechModelInstallError.appDataUnavailable",
      detail: "no home",
    });
    expect(
      model(status("available", "missing"), { offer, install: running() }).offerError,
    ).toBeNull();
  });
});

describe("presentSpeechModel: the removal", () => {
  it("shows a failed removal with its message and detail", () => {
    for (const code of [
      ...SPEECH_MODEL_REMOVE_ERROR_CODES,
      "invalidResponse",
    ] as const) {
      expect(
        model(status("available", "incomplete"), {
          removal: { status: "failed", code, detail: "d" },
        }).removal,
      ).toEqual({
        kind: "failed",
        messageKey: `speechModelRemoveError.${code}`,
        detail: "d",
      });
    }
    expect(
      model(status("available", "missing"), { removal: { status: "removed" } }).removal,
    ).toEqual({ kind: "removed" });
  });
});

describe("the shown model state", () => {
  it("shows the confirmed state while the state comes from an earlier read", () => {
    const old = status("available", "missing");
    const confirmed = { model: "available", read: 5 } as const;
    expect(shownSpeechModelState(old, 4, confirmed)).toBe("available");
    expect(shownSpeechModelState(old, 5, confirmed)).toBe("missing");
    expect(shownSpeechModelState(old, 6, confirmed)).toBe("missing");
    expect(shownSpeechModelState(old, 4, null)).toBe("missing");
    expect(shownSpeechModelState(null, 0, confirmed)).toBeNull();
  });

  it("gives the rows and the model one shown state, and the same object when it agrees", () => {
    const old = status("available", "missing");
    const shown = shownSpeechEngineStatus(old, 1, { model: "available", read: 2 });
    expect(shown?.funAsrNano.model).toBe("available");
    expect(shown?.appleSpeech).toBe(old.appleSpeech);
    expect(rows(shown!, "automatic")[1]).toMatchObject({
      stateKey: "settings.speech.available",
      disabled: false,
      selected: true,
    });
    expect(shownSpeechEngineStatus(old, 2, { model: "available", read: 2 })).toBe(old);
    expect(shownSpeechEngineStatus(old, 1, { model: "missing", read: 2 })).toBe(old);
    expect(shownSpeechEngineStatus(null, 1, { model: "missing", read: 2 })).toBeNull();
  });
});

describe("the confirmations", () => {
  it("enable the confirm action only while the dialog is open and has what it confirms", () => {
    expect(isSpeechConfirmEnabled(true, true)).toBe(true);
    // Closed, as during the exit animation of Radix.
    expect(isSpeechConfirmEnabled(false, true)).toBe(false);
    expect(isSpeechConfirmEnabled(true, false)).toBe(false);
    expect(isSpeechConfirmEnabled(false, false)).toBe(false);
  });

  it("stay open only while the tab shows and offers the operation", () => {
    expect(isSpeechConfirmationShown(true, true)).toBe(true);
    expect(isSpeechConfirmationShown(false, true)).toBe(false);
    expect(isSpeechConfirmationShown(true, false)).toBe(false);
    expect(isSpeechConfirmationShown(false, false)).toBe(false);
  });
});

describe("the live region", () => {
  const kinds = (
    install: SpeechModelResultKinds["install"],
    removal: SpeechModelResultKinds["removal"] = "none",
  ): SpeechModelResultKinds => ({ install, removal });

  it("announces the end of an install and of a removal, and a new operation clears it", () => {
    expect(
      nextSpeechModelAnnouncement(kinds("running"), kinds("installed"), null),
    ).toBe("settings.speechModel.installed");
    expect(nextSpeechModelAnnouncement(kinds("running"), kinds("canceled"), null)).toBe(
      "settings.speechModel.canceled",
    );
    expect(
      nextSpeechModelAnnouncement(kinds("running"), kinds("failed"), null),
    ).toBeNull();
    expect(
      nextSpeechModelAnnouncement(
        kinds("none", "running"),
        kinds("none", "removed"),
        null,
      ),
    ).toBe("settings.speechModel.removed");
    expect(
      nextSpeechModelAnnouncement(
        kinds("none", "running"),
        kinds("none", "failed"),
        null,
      ),
    ).toBeNull();
    // A new install clears the announcement of the removal, and the other way round.
    expect(
      nextSpeechModelAnnouncement(
        kinds("none", "removed"),
        kinds("running", "none"),
        "settings.speechModel.removed",
      ),
    ).toBeNull();
    expect(
      nextSpeechModelAnnouncement(
        kinds("installed", "none"),
        kinds("none", "running"),
        "settings.speechModel.installed",
      ),
    ).toBeNull();
    // A result that the tab drops keeps the key, and the key then gives no text.
    expect(
      nextSpeechModelAnnouncement(
        kinds("installed"),
        kinds("none"),
        "settings.speechModel.installed",
      ),
    ).toBe("settings.speechModel.installed");
  });

  it("says nothing for a result that the tab dropped as out of date", () => {
    expect(
      speechModelAnnouncementKey("settings.speechModel.installed", kinds("installed")),
    ).toBe("settings.speechModel.installed");
    expect(
      speechModelAnnouncementKey("settings.speechModel.installed", kinds("none")),
    ).toBeNull();
    expect(
      speechModelAnnouncementKey("settings.speechModel.canceled", kinds("canceled")),
    ).toBe("settings.speechModel.canceled");
    expect(
      speechModelAnnouncementKey("settings.speechModel.canceled", kinds("none")),
    ).toBeNull();
    expect(
      speechModelAnnouncementKey(
        "settings.speechModel.removed",
        kinds("none", "removed"),
      ),
    ).toBe("settings.speechModel.removed");
    expect(
      speechModelAnnouncementKey("settings.speechModel.removed", kinds("none", "none")),
    ).toBeNull();
    expect(speechModelAnnouncementKey(null, kinds("installed"))).toBeNull();
  });

  it("keeps a key, which the language at render translates", async () => {
    const i18n = await createI18nInstance({ initialPreference: "en" });
    // An install ended in English. The key stays the same when the language changes.
    const announced = nextSpeechModelAnnouncement(
      kinds("running"),
      kinds("installed"),
      null,
    );
    const key = speechModelAnnouncementKey(announced, kinds("installed"));
    expect(key).toBe("settings.speechModel.installed");
    expect(i18n.t(key!)).toBe(en.settings.speechModel.installed);
    await i18n.changeLanguage("zh-CN");
    expect(i18n.t(key!)).toBe(zhCN.settings.speechModel.installed);
    expect(zhCN.settings.speechModel.installed).not.toBe(
      en.settings.speechModel.installed,
    );
    // Another copy removed the model, and the tab dropped the result: the region says nothing.
    expect(speechModelAnnouncementKey(announced, kinds("none"))).toBeNull();
  });
});

describe("the results that a new shown model state makes out of date", () => {
  it("drops a finished install and alreadyInstalled when the model is not available", () => {
    for (const install of [
      { status: "installed" },
      { status: "failed", code: "alreadyInstalled", detail: null },
    ] as const) {
      expect(isSpeechModelInstallResultStale("available", install)).toBe(false);
      expect(isSpeechModelInstallResultStale("missing", install)).toBe(true);
      expect(isSpeechModelInstallResultStale("incomplete", install)).toBe(true);
      expect(isSpeechModelInstallResultStale(null, install)).toBe(false);
    }
  });

  it("drops a cancel and another failure when the model is available", () => {
    for (const install of [
      { status: "canceled" },
      { status: "failed", code: "networkFailed", detail: null },
    ] as const) {
      expect(isSpeechModelInstallResultStale("available", install)).toBe(true);
      expect(isSpeechModelInstallResultStale("missing", install)).toBe(false);
      expect(isSpeechModelInstallResultStale("incomplete", install)).toBe(false);
    }
  });

  it("never drops a running install or nothing", () => {
    for (const state of SPEECH_MODEL_STATES) {
      expect(isSpeechModelInstallResultStale(state, running())).toBe(false);
      expect(isSpeechModelInstallResultStale(state, IDLE_INSTALL)).toBe(false);
    }
  });

  it("drops a removal that ended with success when the model is there, and a failed removal of a model that is gone", () => {
    const failed: SpeechModelRemovalState = {
      status: "failed",
      code: "removeFailed",
      detail: null,
    };
    expect(isSpeechModelRemovalResultStale("missing", failed)).toBe(true);
    expect(isSpeechModelRemovalResultStale("incomplete", failed)).toBe(false);
    expect(isSpeechModelRemovalResultStale("available", failed)).toBe(false);
    expect(isSpeechModelRemovalResultStale("missing", { status: "removed" })).toBe(
      false,
    );
    expect(isSpeechModelRemovalResultStale("available", { status: "removed" })).toBe(
      true,
    );
    expect(isSpeechModelRemovalResultStale("incomplete", { status: "removed" })).toBe(
      true,
    );
    expect(isSpeechModelRemovalResultStale(null, { status: "removed" })).toBe(false);
    for (const state of SPEECH_MODEL_STATES) {
      expect(isSpeechModelRemovalResultStale(state, { status: "running" })).toBe(false);
      expect(isSpeechModelRemovalResultStale(state, IDLE_REMOVAL)).toBe(false);
    }
  });
});
