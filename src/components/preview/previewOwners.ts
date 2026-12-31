/**
 * The owners of the MediaSource controller and of the Web Audio cues of the preview, with the
 * browser, the window client and the playback store behind them. The owners themselves
 * (`mediaSourceOwner.ts`, `nativeCueOwner.ts`) take these parts as dependencies.
 */

import {
  getSourceRevisionKey,
  type AudioProbe,
  type ImportMediaResult,
} from "@/features/media";
import { clearScrubCue, playbackStore, setScrubCue } from "@/features/playback";
import { cueTrace } from "@/features/playback/cueTrace";
import {
  CHROMIUM_SEEK_TAIL_SECONDS,
  createMseController,
  type MseEnvironment,
} from "@/features/playback/mse/controller";
import { createPcmCue } from "@/features/playback/mse/pcmCue";
import { createWebAudioOutput } from "@/features/playback/mse/webAudio";
import { openPreviewWindow } from "@/features/playback/mse/windowClient";
import { pcmWindowRequest } from "@/features/playback/mse/windowRequests";
import {
  previewCueGain,
  previewMutePreferenceStore,
} from "@/features/settings/previewMutePreference";
import { isMacOS } from "@/lib/platform";
import {
  createMediaSourceOwner,
  createMediaSourceStoreActions,
  type MediaSourceOwner,
  type MediaSourcePaneReports,
} from "./mediaSourceOwner";
import {
  createNativeCueOwner,
  type NativeCueElement,
  type NativeCueOwner,
} from "./nativeCueOwner";

/** The browser side of the MediaSource controller. */
const BROWSER_MSE_ENVIRONMENT: MseEnvironment = {
  createMediaSource: () => {
    const source = new MediaSource();
    return { source, url: URL.createObjectURL(source) };
  },
  revokeObjectUrl: (url) => URL.revokeObjectURL(url),
  isTypeSupported: (type) => MediaSource.isTypeSupported(type),
  openWindow: (request, listener) => openPreviewWindow(request, listener),
  // WebView2 is Chromium, which completes no seek just before a hole of the buffered data.
  // WKWebView, the web view of macOS, does (ADR 046).
  seekTailSeconds: isMacOS() ? 0 : CHROMIUM_SEEK_TAIL_SECONDS,
};

/**
 * Calls `callback` at each pointer and key gesture of the document, so a Web Audio cue can
 * start its AudioContext there. Returns a function that stops the calls.
 */
function listenForPreviewGestures(callback: () => void): () => void {
  const options = { capture: true };
  document.addEventListener("pointerdown", callback, options);
  document.addEventListener("keydown", callback, options);
  return () => {
    document.removeEventListener("pointerdown", callback, options);
    document.removeEventListener("keydown", callback, options);
  };
}

/** The audio output of a Web Audio cue, which reports the state of its context to the trace. */
function createTracedWebAudioOutput(gain: number) {
  return createWebAudioOutput(gain, (state) => {
    cueTrace("context", { state });
  });
}

/**
 * Starts the Web Audio cue of `element`, which plays `stream` of `media` (ADR 062). `originSeconds` is
 * the source time of media time 0 of that element.
 */
export function attachNativeCue(
  owner: NativeCueOwner,
  element: NativeCueElement,
  media: ImportMediaResult,
  stream: AudioProbe,
  originSeconds: number,
): void {
  owner.attach(
    element,
    {
      sourceRevisionKey: getSourceRevisionKey(media),
      source: {
        path: media.path,
        size: media.size,
        mtime: media.mtime,
        formatStartTime: media.probe.formatStartTime ?? null,
        audioCodec: stream.codec,
        audioStreamIndex: stream.index,
      },
      originSeconds,
    },
    previewCueGain(previewMutePreferenceStore.getState()),
  );
}

/** The owner of the Web Audio cue of a native source (ADR 062) and of an audio source (ADR 109). */
export function createPreviewNativeCueOwner(): NativeCueOwner {
  return createNativeCueOwner({
    createCue: (target, gain) =>
      createPcmCue({
        videoStartSeconds: target.originSeconds,
        createOutput: createTracedWebAudioOutput,
        gain,
        trace: cueTrace,
        openPcmWindow: (startSeconds, listener) =>
          openPreviewWindow(
            pcmWindowRequest({ ...target.source, container: "native" }, startSeconds),
            listener,
          ),
      }),
    setScrubCue,
    clearScrubCue,
    listenForGestures: listenForPreviewGestures,
    trace: cueTrace,
  });
}

/**
 * The owner of the MediaSource controller and the Web Audio cue of the preview (ADR 046), with
 * the browser, the window client and the playback store behind it. `pane` receives what the
 * pane shows.
 */
export function createPreviewMediaSourceOwner(
  pane: MediaSourcePaneReports,
): MediaSourceOwner {
  return createMediaSourceOwner({
    createController: (element, source, events) =>
      createMseController(element, source, BROWSER_MSE_ENVIRONMENT, events),
    createCue: (source, gain) =>
      createPcmCue({
        videoStartSeconds: source.videoStartSeconds,
        createOutput: createTracedWebAudioOutput,
        gain,
        trace: cueTrace,
        // On FLV the PCM comes with the video windows. Each other source reads its own PCM windows
        // of the audio lane.
        openPcmWindow:
          source.container === "flv"
            ? undefined
            : (startSeconds, listener) =>
                openPreviewWindow(pcmWindowRequest(source, startSeconds), listener),
      }),
    setScrubCue,
    listenForGestures: listenForPreviewGestures,
    trace: cueTrace,
    store: createMediaSourceStoreActions(playbackStore),
    pane,
    // WKWebView, the web view of macOS, completes a seek whose data arrived late on the wrong
    // frame (ADR 046). WebView2 does not.
    repairsLateSeeks: isMacOS(),
    // WKWebView sometimes never ends a seek that starts a few milliseconds after a `seeked`, so
    // the seeks of the store wait a little after each one (ADR 046).
    holdsSeeksAfterSeeked: isMacOS(),
    warn: (message) => {
      console.warn(message);
    },
  });
}
