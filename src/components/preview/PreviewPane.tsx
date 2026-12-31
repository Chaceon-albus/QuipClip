import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { convertFileSrc } from "@tauri-apps/api/core";
import { AudioLines, Loader2 } from "lucide-react";
import { SHORT_STATE_INDICATOR_DELAY_MS } from "@/components/common/delayedIndicator";
import { useDelayedVisibility } from "@/components/common/useDelayedIndicator";
import { useOpenMediaAction } from "@/components/common/useOpenMediaAction";
import { useShortcutLabels } from "@/components/common/useShortcutLabels";
import {
  getSourceRevisionKey,
  mediaStore,
  useAudioOverrides,
  useMediaStore,
  type MediaStoreState,
} from "@/features/media";
import { useWaveformStore, type WaveformStoreState } from "@/features/waveform";
import { waveformController } from "@/features/waveform/instance";
import { useAttachedMediaStore } from "@/features/sequence/attachedMedia";
import { useSequenceMediaStore } from "@/features/sequence/media";
import { useTimelineStore } from "@/features/timeline";
import {
  playbackStore,
  resolveTimecodeDisplay,
  usePlaybackStore,
} from "@/features/playback";
import type { AudioPlayer } from "@/features/playback/audio/audioPlayer";
import { videoStartSeconds } from "@/features/playback/mse/timeline";
import { cueTrace } from "@/features/playback/cueTrace";
import {
  previewCueGain,
  previewElementVolume,
  usePreviewMutePreference,
} from "@/features/settings/previewMutePreference";
import { useTimecodePreference } from "@/features/settings/timecodePreference";
import {
  FRAME_TIMECODE_PLACEHOLDER,
  MILLISECONDS_TIMECODE_PLACEHOLDER,
} from "@/lib/timecode";
import { isMacOS } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { presentDecodeFailure, type DecodeFailureTrigger } from "./decodeFailure";
import { DecodeFailureContent } from "./DecodeFailureContent";
import { createDecodeRecord } from "./decodeRecord";
import { presentDecodeStall } from "./decodeRecovery";
import { EmptyPreview } from "./EmptyPreview";
import {
  INITIAL_PREVIEW_FRAME_RATIO_STATE,
  previewFrameAspectRatio,
  previewFrameStyle,
  previewPictureBox,
  previewPictureBoxStyle,
  previewVideoObjectFit,
  stepPreviewFrameRatio,
} from "./previewAspectRatio";
import { PreviewBoundaryBadges } from "./PreviewBoundaryBadges";
import { PreviewBufferingIndicator } from "./PreviewBufferingIndicator";
import type { MediaSourceOwner } from "./mediaSourceOwner";
import type { NativeCueOwner } from "./nativeCueOwner";
import { nativeAudioTrackRuleApplies } from "./nativeAudioTrack";
import { currentPreviewPlatform } from "./previewPath";
import type { HeldAudioStream } from "./audioStreamChange";
import type { FirstPictureWait } from "./firstPictureWait";
import {
  dismissMediaSourceNotice,
  mediaSourceNoticesFor,
  NO_MEDIA_SOURCE_NOTICES,
  shownMediaSourceNotices as noticesShownFor,
} from "./mediaSourceRules";
import {
  DecodeStallBanner,
  ImportErrorBanner,
  ImportErrorEmptyState,
  FrameExportNoticeBanner,
  MediaSourceNoticeBanner,
  PlaybackErrorBanner,
  WaveformNoticeBanner,
} from "./PreviewNotices";
import { showsNoticeArea } from "./previewNoticeRules";
import { resolveWaveformNotices } from "./waveformNoticeRules";
import { presentFrameExportNotice } from "./frameExportNoticeRules";
import {
  frameExportController,
  useFrameExportStore,
  type FrameExportState,
} from "@/features/frameExport";
import { createSourceLifecycleGuard, formatPreviewTotalDuration } from "./previewFrame";
import { previewPathOf, previewStreamOf } from "./previewSource";
import { SubtitleOverlay } from "./SubtitleOverlay";
import { PreviewTimecode } from "./PreviewTimecode";
import { previewElementKey, previewSequenceGeneration } from "./previewElementKey";
import { useAnchorWait } from "./useAnchorWait";
import { useAudioSourcePlayer } from "./useAudioSourcePlayer";
import { useAudioStreamChange } from "./useAudioStreamChange";
import { useFrameCallbacks } from "./useFrameCallbacks";
import { useNativeAudioTrack } from "./useNativeAudioTrack";
import { useNativePcmCue } from "./useNativePcmCue";
import { useScrubAudioRef } from "./useScrubAudioRef";
import { useVideoEvents } from "./useVideoEvents";
import { useVideoRefCallback } from "./useVideoRefCallback";

// The playback store actions never change, so they are read once instead of through a
// subscription for each one.
const {
  reloadStalledPreview,
  reset: resetPlayback,
  dismissError: dismissPlaybackError,
} = playbackStore.getState();

// The media store actions never change either.
const { dismissError: dismissImportError } = mediaStore.getState();

/**
 * True when a native source plays its frame step cue through Web Audio (ADR 062). In WKWebView
 * the hidden audio element of ADR 019 stops each single burst before its sound starts.
 * WebView2 is Chromium, whose element clock waits for the sound, so Windows keeps the element.
 */
const NATIVE_SOURCE_PCM_CUE = isMacOS();

const selectMediaSources = (state: MediaStoreState) => state.sources;
const selectWaveformSources = (state: WaveformStoreState) => state.sources;
const selectWaveformRunning = (state: WaveformStoreState) => state.runningSourceId;
const selectFrameExportNotice = (state: FrameExportState) => state.notice;
const selectHasFrameExportNotice = (state: FrameExportState) => state.notice !== null;

/**
 * The notice of Export Frame (ADR 069). It belongs to the action, not to the attached clip, so it
 * stays while the preview changes the clip.
 */
function FrameExportNotice({ onReturnFocus }: { onReturnFocus: () => void }) {
  const notice = presentFrameExportNotice(useFrameExportStore(selectFrameExportNotice));
  if (notice === null) {
    return null;
  }
  return (
    <FrameExportNoticeBanner
      // A new notice starts with a full timer.
      key={notice.id}
      notice={notice}
      onDismiss={() => frameExportController.dismissNotice(notice.id)}
      onReturnFocus={onReturnFocus}
    />
  );
}

/**
 * The notices of the audio envelope (ADR 056). They belong to a source of the sequence, not to
 * the attached clip, so they show whatever clip the preview plays. The progress of a job
 * renders this list and not the pane.
 */
function WaveformNotices({ onReturnFocus }: { onReturnFocus: () => void }) {
  const mediaSources = useMediaStore(selectMediaSources);
  const sources = useWaveformStore(selectWaveformSources);
  const runningSourceId = useWaveformStore(selectWaveformRunning);
  const notices = resolveWaveformNotices({ sources, runningSourceId }, mediaSources);
  return notices.map((notice) => (
    <WaveformNoticeBanner
      key={`${notice.kind}-${notice.sourceId}`}
      notice={notice}
      onDismiss={() => waveformController.dismissNotice(notice.sourceId)}
      onReturnFocus={onReturnFocus}
    />
  ));
}

/**
 * The preview of the attached clip, with its notices and the timecode row.
 *
 * The pane holds the state, the conditions of each part, and each ref that more than one part
 * reads. The hooks beside it do the work on the media:
 *
 * - `useVideoRefCallback`, `useVideoEvents` and `useFrameCallbacks`: the video element.
 * - `useAnchorWait`: the bounded wait for the calibration anchor.
 * - `useAudioSourcePlayer`: the player of an audio source, in place of a video element.
 * - `useNativePcmCue` and `useScrubAudioRef`: the two cues of a frame step.
 * - `useNativeAudioTrack` and `useAudioStreamChange`: the effective audio stream.
 *
 * Within each effect phase, React runs the effects, and their cleanups, in the order of the calls
 * below. Layout effects run before passive effects, even when a passive hook appears first. Keep
 * the order of the calls.
 */
export function PreviewPane() {
  const { t } = useTranslation();
  const mediaSources = useMediaStore(selectMediaSources);
  const hasWaveformNotice = useWaveformStore(
    (state) => resolveWaveformNotices(state, mediaSources).length > 0,
  );
  const hasFrameExportNotice = useFrameExportStore(selectHasFrameExportNotice);
  // The media of the clip that the sequence attached (ADR 052). A switch of clip changes it, and
  // the element below mounts again for the new source: the cold switch.
  const status = useAttachedMediaStore((s) => s.status);
  const media = useAttachedMediaStore((s) => s.media);
  const error = useAttachedMediaStore((s) => s.error);
  // The loading indicators show only after a load has lasted SHORT_STATE_INDICATOR_DELAY_MS,
  // so a fast open shows no flash.
  const showLoading = useDelayedVisibility(
    status === "loading",
    SHORT_STATE_INDICATOR_DELAY_MS,
  );
  const openMedia = useOpenMediaAction();
  // The Open button performs the Open Media action, so it declares the same key (ADR 026).
  const shortcutOf = useShortcutLabels();
  const openMediaShortcut = shortcutOf("openMedia");

  const playbackError = usePlaybackStore((s) => s.error);
  const calibrationStatus = usePlaybackStore((s) => s.calibrationStatus);
  const attachedSourceRevisionKey = usePlaybackStore(
    (s) => s.attachedSourceRevisionKey,
  );
  // The decode stall of the element, and the count of the reloads after a stall. A higher count
  // replaces the media elements with new ones for the same source (see `elementKey`).
  const decodeStall = usePlaybackStore((s) => s.decodeStall);
  const reloadGeneration = usePlaybackStore((s) => s.reloadGeneration);
  // True from the start of a recalibration until its new element is ready (ADR 063). The cues
  // wait for it, so they do not load the file beside the new element before its anchor.
  const isRecalibrating = usePlaybackStore((s) => s.isRecalibrating);

  // The mute toggle of the transport bar. Both media elements take it as the `muted`
  // property, which React sets when it creates the node, so a stored value applies before the
  // first play. It changes only what the user hears: the elements still seek, play and report
  // their events, so the calibration, the seeks and the cue of ADR 019 run as before.
  const isMuted = usePreviewMutePreference((s) => s.muted);
  // The volume slider of the transport bar. It too changes only what the user hears. React has
  // no `volume` attribute, so each ref callback below sets the property on its new element
  // before the first play, and the effect below sets it on the elements that exist when it
  // changes.
  const volumePercent = usePreviewMutePreference((s) => s.volumePercent);

  // The generation of the sequence of the shown media. The open of a project gives a new one,
  // also when the first clip is the file that the preview showed (ADR 072).
  const sequenceGeneration = useTimelineStore(previewSequenceGeneration);

  const sourceRevisionKey = getSourceRevisionKey(media);
  // The key of the media elements and of the components that follow the video element. A new
  // source, a reload after a decode stall, a recalibration and a new sequence from an open give a
  // new key, so React builds new elements. A media element does not play or seek again after a
  // decode error, and a new one does. A new element also calibrates from its own first frame
  // (ADR 063).
  const elementKey = previewElementKey(
    sourceRevisionKey,
    sequenceGeneration,
    reloadGeneration,
  );
  const [previousMedia, setPreviousMedia] = useState(media);
  // The generation part of the element key that the pane last rendered (ADR 072).
  const [previousSequenceGeneration, setPreviousSequenceGeneration] =
    useState(sequenceGeneration);
  // The same generation after the commit, for the listener of the audio-stream overrides, which
  // outlives the render that started it. An override that changes with a new sequence belongs to
  // the elements that the next commit builds.
  const committedSequenceGenerationRef = useRef(sequenceGeneration);
  useLayoutEffect(() => {
    committedSequenceGenerationRef.current = sequenceGeneration;
  }, [sequenceGeneration]);
  // What made the web view fail to play the source, or null while it plays: the element
  // fired `error`, or the picture check found no picture. The pane then shows the
  // decode-failure panel in place of the element.
  const [failureTrigger, setFailureTrigger] = useState<DecodeFailureTrigger | null>(
    null,
  );
  const decodeFailed = failureTrigger !== null;
  // Whether the committed render shows the decode-failure panel, for the listener of the
  // audio-stream overrides, which outlives the render that started it (ADR 070).
  const decodeFailedRef = useRef(false);
  // The stall whose notice the user closed. The notice stays hidden for that stall only, so a
  // later stall shows it again.
  const [dismissedStall, setDismissedStall] = useState<typeof decodeStall>(null);
  // The picture ratio that the video element last reported. The frame takes it while it holds
  // the element (see `stepPreviewFrameRatio` and `previewFrameAspectRatio`).
  const [frameRatio, setFrameRatio] = useState(INITIAL_PREVIEW_FRAME_RATIO_STATE);

  const videoRef = useRef<HTMLVideoElement | null>(null);
  // The element whose decode failure the pane is about to show. The handler sets it at once, before
  // the failure renders, so the follower of the native audio track leaves that element alone
  // (ADR 070). A new element clears it.
  const failedElementRef = useRef<HTMLVideoElement | null>(null);
  // What the elements showed of their sources, which tells a stall from a failure (ADR 039).
  const [decodeRecord] = useState(createDecodeRecord);
  // The notices about a video that plays through FFmpeg (ADR 046), for the source revision they
  // belong to, and the ones that the user dismissed.
  const [mediaSourceNotices, setMediaSourceNotices] = useState(NO_MEDIA_SOURCE_NOTICES);

  // The focus target when a notice that held the focus leaves: the user closed it, or the
  // store removed it. The section holds the notices, so the focus stays where the user was,
  // and the next Tab goes on from the preview. The section is not a control, so it does not
  // own a key: Space and the other window shortcuts keep working.
  const sectionRef = useRef<HTMLElement | null>(null);
  const returnFocusToPreview = useCallback(() => {
    sectionRef.current?.focus({ preventScroll: true });
  }, []);
  const [sourceGuard] = useState(() => createSourceLifecycleGuard());

  // The MediaSource controller and the Web Audio cue of the element of a MediaSource source
  // (ADR 046). The video ref callback below builds the owner at its first call, starts them
  // after the store attaches the element, and stops them when the element leaves the tree.
  const mediaSourceOwnerRef = useRef<MediaSourceOwner | null>(null);

  // The hidden element of the frame step cue (ADR 019) that the scrub ref callback below holds,
  // so the volume reaches it.
  const scrubAudioRef = useRef<HTMLAudioElement | null>(null);

  // The Web Audio cue of a native source on macOS (ADR 062), and of an audio source (ADR 109). The
  // effects below build the owner when they first start a cue.
  const nativeCueOwnerRef = useRef<NativeCueOwner | null>(null);

  // The player of an audio source (ADR 109), in place of a video element, and the stream that it reads.
  const audioPlayerRef = useRef<AudioPlayer | null>(null);
  const audioPlayerStreamRef = useRef<HeldAudioStream | null>(null);

  // The elements follow the volume. The audio player and the Web Audio cues follow the mute toggle and
  // the volume through their gain (ADR 046, ADR 062).
  useEffect(() => {
    const volume = previewElementVolume(volumePercent);
    if (videoRef.current) {
      videoRef.current.volume = volume;
    }
    if (scrubAudioRef.current) {
      scrubAudioRef.current.volume = volume;
    }
    const gain = previewCueGain({ muted: isMuted, volumePercent });
    mediaSourceOwnerRef.current?.setGain(gain);
    nativeCueOwnerRef.current?.setGain(gain);
    audioPlayerRef.current?.setGain(gain);
  }, [isMuted, volumePercent]);

  // The wait follows the deferred navigation of the store (`anchorWait.ts`).
  const anchorWait = useAnchorWait(videoRef, sourceGuard);

  // The trace of the frame step cue records each change of the visibility of the page, because
  // a hidden window can stop the audio of the cue (ADR 077).
  useEffect(() => {
    const onVisibilityChange = () => {
      cueTrace("visibility", { state: document.visibilityState });
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, []);

  // The approximate clock needs no render-phase reset here. `attach` and `detach` null the
  // store field, which also covers an element replaced without a media change.

  // Clear a decode failure for every new media object, including a re-import of the same
  // file, which keeps its revision key. Otherwise the import reports success and the pane keeps
  // the decode-failure panel.
  if (previousMedia !== media) {
    setPreviousMedia(media);
    setFailureTrigger(null);
    // A new import of the open file keeps the element and its controller, so it keeps their
    // notices too.
    setMediaSourceNotices((notices) =>
      mediaSourceNoticesFor(notices, getSourceRevisionKey(media)),
    );
    // The ratio resets with no media, and a new source keeps it until its element reports.
    setFrameRatio((current) =>
      stepPreviewFrameRatio(current, {
        type: "mediaChanged",
        hasMedia: media !== null,
      }),
    );
  }

  // A new sequence from the open of a project builds new media elements, also for the file that
  // the preview showed (ADR 072). The states that the pane keeps for a revision belong to the
  // elements and the controller before the open, so they go before the new element attaches its
  // controller in the commit of this render: the decode failure, the notices of the MediaSource
  // controller, the sources that decoded in part, and the scan of a stall reload.
  if (previousSequenceGeneration !== sequenceGeneration) {
    setPreviousSequenceGeneration(sequenceGeneration);
    setFailureTrigger(null);
    setMediaSourceNotices({ ...NO_MEDIA_SOURCE_NOTICES, sourceRevisionKey });
    decodeRecord.restart();
  }

  // Reset playback store if media disappears
  useEffect(() => {
    if (!media) {
      resetPlayback();
    }
  }, [media]);

  // A new media object starts the record of the sources that decode in part again, so an error
  // of a new element is a stall only after this load proved it. The element on screen keeps its
  // own evidence, which came from the same file.
  //
  // A new import of the open file keeps the revision key, so the stalled element keeps its key
  // and React does not replace it. During a decode stall the import therefore reloads the
  // element, at the start of the source. Without a stall, and for another file, the reload does
  // nothing.
  useEffect(() => {
    decodeRecord.restart();
    if (media) {
      reloadStalledPreview(getSourceRevisionKey(media));
    }
  }, [media, decodeRecord]);

  // Synchronously activate / deactivate source identity before browser paint (ADR 003)
  useLayoutEffect(() => {
    sourceGuard.activate(sourceRevisionKey);
    return () => {
      sourceGuard.deactivate(sourceRevisionKey);
    };
  }, [sourceRevisionKey, sourceGuard]);

  const mediaPath = media?.path;
  const mediaProbe = media?.probe;
  const mediaFileName = media?.fileName;
  // The audio stream that the preview reads: the effective stream of the source (ADR 070). A
  // change of the override renders the pane again, so the PCM cue of a native source follows it.
  const audioOverrides = useAudioOverrides();
  const previewStream = useMemo(
    () => (media ? previewStreamOf(media, audioOverrides) : null),
    [media, audioOverrides],
  );
  const previewStreamIndex = previewStream?.index ?? null;
  // How the element plays the source: through the asset protocol, or through a MediaSource that
  // the ref owner below starts (ADR 046).
  const previewPath = useMemo(
    () => (media ? previewPathOf(media, previewStream) : null),
    [media, previewStream],
  );
  const isMediaSource = previewPath?.kind === "mediaSource";
  const isAudio = previewPath?.kind === "audio";

  // What the decode-failure panel says about this source and its trigger.
  const decodeFailure = useMemo(
    () =>
      failureTrigger === null || mediaProbe === undefined || mediaFileName === undefined
        ? null
        : presentDecodeFailure({
            probe: mediaProbe,
            fileName: mediaFileName,
            trigger: failureTrigger,
            platform: currentPreviewPlatform(),
          }),
    [failureTrigger, mediaProbe, mediaFileName],
  );

  // The frame takes the ratio of the picture while it holds the video element, and 16:9 for
  // the empty state, the loading state, the import-error view, the decode-failure panel and an audio
  // source.
  const shownRatio = isAudio ? INITIAL_PREVIEW_FRAME_RATIO_STATE : frameRatio;
  const frameAspectRatio = previewFrameAspectRatio(shownRatio, {
    hasMedia: media !== null,
    decodeFailed,
  });
  const frameStyle = previewFrameStyle(frameAspectRatio);
  // The box of the picture inside the frame. It is smaller than the frame on one axis when the
  // picture is wider or taller than the limits of the frame ratio, and the element then adds
  // bars. The subtitle and the In and Out badges take this box, so they stay on the picture.
  const pictureBoxStyle = previewPictureBoxStyle(
    previewPictureBox(shownRatio, frameAspectRatio),
  );
  // The picture fills the frame while the frame has its ratio. It then covers the content box
  // of the snapped frame (`preview-frame-fit`), which is on whole device pixels under the
  // conditions that `previewVideoObjectFit` names. It keeps its shape with bars otherwise.
  const videoObjectFit = previewVideoObjectFit(shownRatio, frameAspectRatio);

  // The wait for the first frame callback of an MP4 whose import gives the time of its first
  // picture, or null for each other source (ADR 107). The frame callback loop starts and ends it.
  const firstPictureWaitRef = useRef<FirstPictureWait | null>(null);

  const videoSrc = useMemo(
    () => (mediaPath === undefined ? undefined : convertFileSrc(mediaPath)),
    [mediaPath],
  );

  // True while the Web Audio cue is the cue of a native source on macOS (ADR 062), from a ready
  // calibration on. The hidden audio element below stays out of the tree while this flag holds,
  // and it is the cue in every other case, such as a calibration that is unavailable.
  const usesNativePcmCue =
    NATIVE_SOURCE_PCM_CUE &&
    media !== null &&
    previewStream !== null &&
    previewPath?.kind === "native" &&
    !decodeFailed &&
    !isRecalibrating &&
    attachedSourceRevisionKey === sourceRevisionKey &&
    calibrationStatus === "ready" &&
    videoStartSeconds(media.probe.videoStartPts, media.probe.videoTimeBase) !== null;
  useNativePcmCue({
    usesNativePcmCue,
    sourceRevisionKey,
    elementKey,
    previewStreamIndex,
    videoRef,
    nativeCueOwnerRef,
  });

  // An audio source plays in a player of its own, with its step cue (ADR 109).
  const playsAudio = isAudio && !decodeFailed;
  useAudioSourcePlayer({
    playsAudio,
    elementKey,
    decodedSources: decodeRecord.decodedSources,
    nativeCueOwnerRef,
    audioPlayerRef,
    audioPlayerStreamRef,
    setFailureTrigger,
  });

  // The audio track of a native element on macOS follows the effective stream (ADR 070, "The
  // native preview"). An element that does not play again is left alone: a stalled one (ADR 039),
  // one that failed to decode, and one that a recalibration retired (ADR 063). A MediaSource
  // element is never touched: its windows map the effective stream.
  const followsNativeAudioTrack =
    media !== null &&
    previewPath !== null &&
    previewStreamIndex !== null &&
    !decodeFailed &&
    decodeStall === null &&
    !isRecalibrating &&
    attachedSourceRevisionKey === sourceRevisionKey &&
    nativeAudioTrackRuleApplies({
      platform: currentPreviewPlatform(),
      pathKind: previewPath.kind,
      probe: media.probe,
    });
  useNativeAudioTrack({
    followsNativeAudioTrack,
    sourceRevisionKey,
    elementKey,
    previewStreamIndex,
    videoRef,
    failedElementRef,
  });

  // A change of the effective audio stream replaces the reader of the old one (ADR 070).
  useAudioStreamChange({
    committedSequenceGenerationRef,
    decodeFailedRef,
    audioPlayerStreamRef,
    mediaSourceOwnerRef,
    nativeCueOwnerRef,
    setMediaSourceNotices,
    setFailureTrigger,
  });

  const { videoEvents, provePicture, stopPictureCheck, reportMediaSourceFailure } =
    useVideoEvents({
      sourceRevisionKey,
      media,
      previewPath,
      sourceGuard,
      decodeRecord,
      failedElementRef,
      firstPictureWaitRef,
      setFrameRatio,
      setFailureTrigger,
    });
  // Publish the failure state of this render for the listener of the audio-stream overrides.
  useLayoutEffect(() => {
    decodeFailedRef.current = decodeFailed;
  });

  const videoRefCallback = useVideoRefCallback({
    videoRef,
    failedElementRef,
    mediaSourceOwnerRef,
    anchorWait,
    rescanGenerations: decodeRecord.rescanGenerations,
    stopPictureCheck,
    reportMediaSourceFailure,
    setMediaSourceNotices,
  });
  const scrubAudioRefCallback = useScrubAudioRef(scrubAudioRef);

  // The frame callbacks of the video element calibrate the source and report its frames (ADR 003).
  useFrameCallbacks({
    sourceRevisionKey,
    elementKey,
    media,
    isMediaSource,
    decodeFailed,
    sourceGuard,
    decodeRecord,
    provePicture,
    videoRef,
    firstPictureWaitRef,
  });

  // The format of the open source: the user's preference, with milliseconds for a source
  // without a single nominal rate (ADR 028). With no source, the placeholder follows the
  // preference alone.
  const timecodePreference = useTimecodePreference((s) => s.format);
  const probe = media?.probe;
  const timecodeDisplay = useMemo(
    () => resolveTimecodeDisplay(timecodePreference, probe),
    [timecodePreference, probe],
  );
  // The timecode row shows the position on the sequence (ADR 052): the virtual media of the
  // sequence, which is the media of the one clip when there is one clip. The decode stall
  // reports a position of the attached element, so it keeps the format of that clip.
  const sequenceMedia = useSequenceMediaStore((s) => s.media);
  const sequenceProbe = sequenceMedia?.probe;
  const sequenceTimecodeDisplay = useMemo(
    () => resolveTimecodeDisplay(timecodePreference, sequenceProbe),
    [timecodePreference, sequenceProbe],
  );
  const noMediaPlaceholder =
    timecodePreference === "frames"
      ? FRAME_TIMECODE_PLACEHOLDER
      : MILLISECONDS_TIMECODE_PLACEHOLDER;

  // The conditions of the notices, named once. The import error shows as the empty-state view
  // with no media and as a banner with media. The notification area shows the loading chip and
  // the two banners, and the In and Out badges hide while it shows one.
  const hasImportError = status === "error" && error !== null;
  const showsPlaybackErrorBanner = playbackError !== null && !decodeFailed;
  const shownStall =
    decodeStall !== null && decodeStall !== dismissedStall && !decodeFailed
      ? decodeStall
      : null;
  const shownMediaSourceNotices = decodeFailed
    ? []
    : noticesShownFor(mediaSourceNotices, sourceRevisionKey);
  const hasNotice =
    showLoading ||
    hasImportError ||
    showsPlaybackErrorBanner ||
    shownStall !== null ||
    shownMediaSourceNotices.length > 0 ||
    hasWaveformNotice ||
    hasFrameExportNotice;

  const totalTimeDisplay = sequenceMedia
    ? formatPreviewTotalDuration(
        sequenceMedia.probe.approximateDurationSeconds,
        sequenceMedia.probe.videoDurationTicks,
        sequenceMedia.probe.videoTimeBase,
        sequenceTimecodeDisplay,
      )
    : noMediaPlaceholder;

  // The preview stays dark in both themes. The `dark` class makes every theme token and
  // every `dark:` variant inside the section use the dark value, so text, controls and the
  // styled scrollbars keep their contrast on the dark surface in the light theme.
  // `scheme-dark` gives native widgets, such as a future `<video controls>`, the dark color
  // scheme. Tooltips and menus render in a portal under <body>, so they keep the app theme.
  // `tabIndex={-1}` lets `returnFocusToPreview` focus the section without a Tab stop, and
  // `outline-none` hides a ring there, because the focus lands on no control. The label names
  // the section, because a focusable area needs an accessible name.
  return (
    <section
      ref={sectionRef}
      // The focus target of a control that a recalibration removes, also from the status bar
      // (`previewRegion.ts`, ADR 063).
      data-preview-region=""
      tabIndex={-1}
      aria-label={t("preview.regionLabel")}
      className="dark flex min-h-[200px] flex-1 flex-col overflow-hidden bg-preview-background p-3 text-preview-foreground scheme-dark outline-none select-none"
    >
      {/* The preview area. It is a size container, so the frame fits itself into it with
          CSS alone (`preview-frame-fit`), and it takes its size from the layout, so a new
          frame ratio moves nothing around it. */}
      <div className="@container-size relative flex min-h-0 flex-1 items-center justify-center">
        {/* The frame, at the ratio of the picture while it shows one and at 16:9 otherwise.
            The notices and the buffering spinner are anchored to its corners. They sit
            outside the surface, so a notice wider than a narrow frame is not clipped. */}
        <div className="relative preview-frame-fit" style={frameStyle}>
          {/* The surface clips the picture to the corners of the frame. It takes a dashed
              border while it is empty, so it reads as a placeholder. */}
          <div
            className={cn(
              "flex size-full items-center justify-center overflow-hidden rounded-preview-frame border border-preview-border bg-preview-surface shadow-xs",
              !media && (status === "idle" || status === "error") && "border-dashed",
            )}
          >
            {media ? (
              <>
                {/* Loaded Video Surface: Preserved during replacements or error states */}
                {decodeFailed ? (
                  /* Decode-failure panel: what the system player cannot decode, the step
                     that can make the file play, and the Open Media action for another file.
                     The panel scrolls when the preview is too small to hold it. */
                  <div
                    className="flex max-h-full w-full max-w-md flex-col items-center gap-2 overflow-y-auto p-4 text-center"
                    aria-live="polite"
                    // The up and down arrows scroll the panel while it overflows and one of
                    // its controls has the focus (`SCROLL_KEYS_ATTRIBUTE`).
                    data-scroll-keys
                  >
                    <DecodeFailureContent
                      failure={decodeFailure}
                      onOpenMedia={openMedia}
                      openMediaKeys={openMediaShortcut?.aria}
                    />
                  </div>
                ) : isAudio ? (
                  /* An audio source has no picture (ADR 109). `useAudioSourcePlayer` plays it. */
                  <div
                    role="img"
                    aria-label={t("preview.audioLabel", { fileName: media.fileName })}
                    className="flex max-w-full flex-col items-center gap-3 p-4 text-center"
                  >
                    <div className="grid size-12 shrink-0 place-items-center rounded-xl border border-preview-border bg-preview-background text-preview-muted">
                      <AudioLines className="size-6" />
                    </div>
                    <p className="line-clamp-2 text-sm font-medium wrap-anywhere text-preview-foreground">
                      {media.fileName}
                    </p>
                  </div>
                ) : (
                  <video
                    ref={videoRefCallback}
                    key={elementKey}
                    playsInline
                    muted={isMuted}
                    preload="metadata"
                    // The native player features stay off, so no control outside the playback
                    // store plays, seeks or moves the picture (ADR 003). Each attribute only
                    // removes a control, a menu item, or a way to show the picture in another
                    // window or on another screen. None changes playback, seeking or the frame
                    // callbacks, and an engine that does not know one ignores it: WebKit has
                    // no `controlsList`. The context menu rule (`contextMenuPolicy.ts`) keeps
                    // the native menu of the element closed, with its Loop and Show Controls.
                    disablePictureInPicture
                    disableRemotePlayback
                    controlsList="nodownload noplaybackrate noremoteplayback nofullscreen"
                    // A MediaSource source gets its object URL from its controller (ADR 046).
                    src={isMediaSource ? undefined : videoSrc}
                    aria-label={t("preview.videoPlayerLabel", {
                      fileName: media.fileName,
                    })}
                    className={cn(
                      "h-full w-full",
                      videoObjectFit === "fill" ? "object-fill" : "object-contain",
                    )}
                    {...videoEvents}
                  />
                )}

                {/* Hidden audio element for scrub bursts on frame step (ADR 019).
                    Gated on:
                    1. media.probe.audio: null when the source has no audio stream. Mount nothing then.
                    2. !decodeFailed: web view could not decode the source. Mount nothing then.
                    3. attachedSourceRevisionKey === sourceRevisionKey: the identity comparison keeps
                       React from constructing the node at all, React assigns `src` at construction
                       so a fetch would start before insertion, and a boolean such as isAttached
                       cannot serve because the render that first carries a new source still holds
                       the previous source store state.
                    4. calibrationStatus !== "calibrating": keeps the element out until the calibration
                       anchor is taken by the first requestVideoFrameCallback (ADR 003), preventing a
                       competing range request during that window. A source whose calibration resolves
                       straight to "unavailable" mounts at attach time, which is correct because such a
                       source has no anchor to protect.
                    5. !usesNativePcmCue: on macOS a ready calibration starts the Web Audio cue of
                       ADR 062 in place of this element, so the element does not load the file a
                       second time. The element stays the cue in each case that the Web Audio cue does
                       not cover, such as a calibration that is unavailable.
                    6. !isRecalibrating: a recalibration replaces the video element (ADR 063). The
                       first render of the new element still reads the calibration status of the
                       old one, so test 4 alone would mount this element beside the new video
                       element, and its load could delay the anchor.
                    The element is never drawn (`hidden`), so it has no control, no context menu and no
                    picture, and it needs none of the native feature attributes of the video. */}
                {media.probe.audio &&
                  !decodeFailed &&
                  previewPath?.kind === "native" &&
                  attachedSourceRevisionKey === sourceRevisionKey &&
                  calibrationStatus !== "calibrating" &&
                  !usesNativePcmCue &&
                  !isRecalibrating && (
                    <audio
                      ref={scrubAudioRefCallback}
                      key={`scrub-${elementKey}`}
                      muted={isMuted}
                      preload="auto"
                      src={videoSrc}
                      aria-hidden="true"
                      className="hidden"
                    />
                  )}
              </>
            ) : (
              /* Full Empty / Loading / Error State when no media is loaded */
              <>
                {showLoading && (
                  <div
                    className="flex flex-col items-center justify-center gap-2 text-xs text-preview-muted"
                    aria-live="polite"
                  >
                    <Loader2 className="size-6 animate-spin text-primary" />
                    <span>{t("preview.loading")}</span>
                  </div>
                )}

                {/* An import that failed with no video open: what failed, what to do, and
                    the actions, in the layout of the empty state. */}
                {hasImportError && <ImportErrorEmptyState error={error} />}

                {/* Empty state: what to do, and the ways to open a file. */}
                {status === "idle" && (
                  <EmptyPreview
                    onOpenMedia={openMedia}
                    openMediaKeys={openMediaShortcut?.aria}
                  />
                )}
              </>
            )}
          </div>

          {media && (
            <>
              {/* The subtitle of the frame, near the bottom of the picture box (ADR 085). It
                  comes first, so the badges, the spinner and the notices are drawn over it. */}
              {!decodeFailed && <SubtitleOverlay pictureBoxStyle={pictureBoxStyle} />}

              {/* The In and Out badges, in the top-left corner of the picture box. They hide
                  while a notice shows, because the notices stack from the same corner. They
                  come before the spinner and the notices, which are drawn over them. Keyed on
                  the source, so a source change starts them again with no badge. */}
              {!decodeFailed && (
                <PreviewBoundaryBadges
                  key={`boundary-${sourceRevisionKey}`}
                  suppressed={hasNotice}
                  pictureBoxStyle={pictureBoxStyle}
                />
              )}

              {/* The buffering spinner, in the bottom-right corner, clear of the notices.
                  Keyed on the video element, so a source change and a reload start it again
                  with the listeners on the new element. */}
              {!decodeFailed && (
                <PreviewBufferingIndicator
                  key={`buffering-${elementKey}`}
                  elementRef={isAudio ? audioPlayerRef : videoRef}
                />
              )}
            </>
          )}

          {/* The notification area. The notices stack from the top, so a loading
              chip, an import error and a playback error never cover each other. The
              area lets the pointer through, and each notice takes it back, so the
              gaps between the notices pass the pointer to the picture. The area ends
              above the bottom of the preview area (`preview-notice-area`), and the
              stack scrolls when it is taller, so it never covers the timecode row. The
              stack widens past a frame too narrow to read the notices in, centred on
              the frame, and the chip keeps to the left edge of the banners
              (`preview-notice-fit`). The area also shows for the
              notice of Export Frame when no clip is attached (`showsNoticeArea`). */}
          {showsNoticeArea(media !== null, hasFrameExportNotice) && (
            <div className="pointer-events-none absolute inset-x-3 top-3 z-10 flex preview-notice-area flex-col">
              {/* The up and down arrows scroll the stack while it overflows and one of
                  its controls has the focus (`SCROLL_KEYS_ATTRIBUTE`). */}
              <div
                className="preview-notice-fit flex min-h-0 flex-col gap-2 overflow-y-auto empty:hidden"
                data-scroll-keys
              >
                {media && (
                  <>
                    {showLoading && (
                      <div
                        className="pointer-events-auto flex items-center gap-2 self-start rounded-md border border-border/80 bg-background/90 px-2.5 py-1 text-xs text-foreground shadow-md backdrop-blur-xs"
                        aria-live="polite"
                      >
                        <Loader2 className="size-3.5 animate-spin text-primary" />
                        <span>{t("preview.loading")}</span>
                      </div>
                    )}
                    {hasImportError && (
                      <ImportErrorBanner
                        error={error}
                        onDismiss={dismissImportError}
                        onReturnFocus={returnFocusToPreview}
                      />
                    )}
                    {showsPlaybackErrorBanner && (
                      <PlaybackErrorBanner
                        key={playbackError}
                        code={playbackError}
                        onDismiss={dismissPlaybackError}
                        onReturnFocus={returnFocusToPreview}
                      />
                    )}
                    {shownStall !== null && (
                      <DecodeStallBanner
                        notice={presentDecodeStall(shownStall, timecodeDisplay)}
                        onDismiss={() => setDismissedStall(shownStall)}
                        onReturnFocus={returnFocusToPreview}
                      />
                    )}
                    <WaveformNotices onReturnFocus={returnFocusToPreview} />
                    {shownMediaSourceNotices.map((messageKey) => (
                      <MediaSourceNoticeBanner
                        key={messageKey}
                        messageKey={messageKey}
                        onDismiss={() =>
                          setMediaSourceNotices((current) =>
                            dismissMediaSourceNotice(current, messageKey),
                          )
                        }
                        onReturnFocus={returnFocusToPreview}
                      />
                    ))}
                  </>
                )}
                {/* The notice of Export Frame belongs to the action, so it stays
                    when no clip is attached (ADR 069). */}
                <FrameExportNotice onReturnFocus={returnFocusToPreview} />
              </div>
            </div>
          )}
        </div>
      </div>

      {/* Preview Bottom Row: Timecode. `h-6` holds the row at a fixed height, so the video
          frame above keeps its size. Tabular figures keep every digit the same width, so
          the value does not shift while it counts. With no media, both values are
          placeholders in the muted colour, because no time is known. The row is `relative`,
          so the error of the typed timecode is placed against it and is never wider than the
          pane (PreviewTimecode). The size of the main window at start repeats the height of
          the row, `pt-2` and `h-6`, and the `p-3` of the section
          (`src-tauri/src/main_window.rs`, ADR 081). `startupWindowSize.test.ts` compares
          them. */}
      <div className="relative flex shrink-0 items-center justify-between px-1 pt-2">
        <div className="flex h-6 items-center font-mono text-[15px] leading-none font-medium tracking-tight tabular-nums">
          {sequenceMedia ? (
            <PreviewTimecode
              probe={sequenceMedia.probe}
              display={sequenceTimecodeDisplay}
              decodeFailed={decodeFailed}
            />
          ) : (
            <span className="text-preview-muted">{noMediaPlaceholder}</span>
          )}
          <span className="mx-1 text-preview-muted/60">/</span>
          <span className="text-preview-muted">{totalTimeDisplay}</span>
        </div>
      </div>
    </section>
  );
}
