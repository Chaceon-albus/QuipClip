/** Sequences of audio clips for the tests of ADR 109. */

import { audioStepRate } from "@/features/media/audioSource";
import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import type { ImportMediaResult } from "@/features/media/types";
import { createPlaybackStore } from "@/features/playback";
import { createAudioTimeline } from "@/features/playback/audio/audioTimeline";
import type { SequenceSource } from "@/features/timeline/sequence";
import { createTimelineStore } from "@/features/timeline/store";
import type { Pts, Rational, TickCount } from "@/types/project";
import { sequenceAudioSteps } from "./audioSteps";
import { createSequencePlayback, type SequencePlaybackState } from "./playback";
import { virtualMediaOf } from "./virtualMedia";

/** The time base of an audio file, its length in ticks, and its start PTS, which is 0 by default. */
export type AudioFile = readonly [timeBase: Rational, length: number, start?: number];

/** A WAV file: one tick is one sample. */
export const wav = (rate: number, samples: number): AudioFile => [
  { n: 1, d: rate },
  samples,
];

/** A sequence with one clip of each file, with the facts that the page has for it. The first is attached. */
export function audioSequence(...files: readonly AudioFile[]) {
  const media: Record<string, ImportMediaResult> = {};
  const facts: SequenceSource[] = [];
  const clips = files.map(([videoTimeBase, length, start = 0], index) => {
    const id = `/${index}.wav`;
    const probe = {
      videoTimeBase,
      videoStartPts: String(start) as Pts,
      videoEndPts: String(start + length) as Pts,
      videoDurationTicks: String(length) as TickCount,
      approximateDurationSeconds: (length * videoTimeBase.n) / videoTimeBase.d,
    };
    const rate = audioStepRate(videoTimeBase);
    media[id] = {
      path: id,
      size: 1024,
      mtime: 1_724_976_000,
      probe: { ...probe, avgFrameRate: rate, rFrameRate: rate, audioOnly: true },
    } as unknown as ImportMediaResult;
    facts.push({ id, ...probe, audioOnly: true });
    return { id: `clip ${index}`, sourceId: id };
  });
  const store = createTimelineStore();
  store.getState().insertClips(0, clips, facts);
  store.getState().setAttachedClip(clips[0].id);
  const timeline = store.getState();
  const { virtual } = timeline;
  const probe = virtualMediaOf(timeline, media)?.probe;
  const steps = sequenceAudioSteps(virtual, media);
  if (virtual === null || probe === undefined || steps === null) {
    throw new Error("not a sequence of several audio clips");
  }
  return {
    store,
    media,
    virtual,
    /** The probe of the sequence, which the interface reads. */
    probe,
    steps,
    /** The place of a tick of a clip, in ticks of the sequence. Both count from 0. */
    at: (index: number, tick: number): bigint =>
      virtual.clips[index].startTicks + BigInt(tick) * virtual.clips[index].scale,
    /** The PTS of a place of the sequence. */
    ptsOf: (place: bigint): Pts => String(BigInt(virtual.originPts) + place) as Pts,
  };
}

/**
 * The playback of such a sequence, with an element that has the steps of the audio player and makes no
 * sound. A seek runs until `present`.
 */
export function playAudioSequence(sequence: ReturnType<typeof audioSequence>) {
  const { media, ptsOf, store: timeline } = sequence;
  const playback = createPlaybackStore();
  const { store } = createSequencePlayback({
    playback,
    timeline,
    media: () => media,
    timer: () => () => {},
  });
  let loaded: string | null = null;
  let present = (): void => {};
  let stall = (): void => {};

  /** Gives the playback the element of the clip that the preview shows now. */
  const load = (): void => {
    const { attachedClipId, clips } = timeline.getState();
    const clip = clips.find(({ id }) => id === attachedClipId);
    const source = clip === undefined ? undefined : media[clip.sourceId];
    const times = source === undefined ? null : createAudioTimeline(source.probe);
    if (attachedClipId === loaded || source === undefined || times === null) {
      return;
    }
    loaded = attachedClipId;
    let time = 0;
    const element = {
      seeking: false,
      readyState: 4,
      duration: times.durationSeconds,
      paused: true,
      get currentTime() {
        return time;
      },
      set currentTime(value: number) {
        time = Math.min(value, times.durationSeconds);
        element.seeking = true;
      },
      play: () => {
        element.paused = false;
      },
      pause: () => {
        element.paused = true;
      },
    };
    const key = getSourceRevisionKey(source);
    const { path, size, mtime, probe } = source;
    playback.getState().attach({ path, size, mtime, ...probe }, element);
    playback.getState().syncReady(key, element);
    present = () => {
      element.seeking = false;
      const step = Math.min(times.stepAt(time), times.end.lastStep);
      playback
        .getState()
        .syncPresentedFrame(key, times.stepMediaTime(step), undefined, element);
    };
    stall = () => {
      playback.getState().syncDecodeStall(key, element);
    };
    if (!element.seeking) {
      present();
    }
  };
  load();

  return {
    state: (): SequencePlaybackState => store.getState(),
    /** Seeks to a place of the sequence, and returns the state while the seek runs. */
    seek: (place: bigint): SequencePlaybackState => {
      store.getState().seekToPts(ptsOf(place));
      load();
      return store.getState();
    },
    /** The element reports the step of its position. */
    present: (): SequencePlaybackState => {
      present();
      return store.getState();
    },
    /** The decoder of the element fails. */
    stall: (): SequencePlaybackState => {
      stall();
      return store.getState();
    },
  };
}
