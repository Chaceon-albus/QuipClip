/**
 * The player of an audio source (ADR 109). It plays the PCM of FFmpeg with Web Audio, and it has the
 * properties, the methods and the events of a media element that the preview and the playback store
 * read.
 *
 * It gives the sound to Web Audio in chunks, each at its own frame of the `AudioContext`. A **run** is
 * a series of chunks with no gap between them. A play, a seek during a playback, and PCM that comes too
 * late start a new run. The position is the sample that leaves the output now. It counts from the start
 * of the run on the clock of the context.
 *
 * Web Audio is ahead of that position by the latency of the output. So the player keeps the sample that
 * the next run starts with apart from the position. A pause leaves the position at the sound that the
 * user hears then, and the sound that is already on its way does not play again. When no sample is left
 * behind it, the next run has none. It has only the time in which that sound leaves the output.
 *
 * No part of the playback needs a timer or an animation frame, because a hidden window has neither in
 * time. The `ended` event of a chunk gives the next one, and the end of a silent chunk behind the last
 * sample tells that the sound of the run left the output.
 *
 * An action of the store sends its events in a microtask, as those of a media element come in a task of
 * their own. So no event comes inside an action of the store. The events that the end of a chunk or new
 * PCM cause come at once, because the web view calls the player then.
 */

import type { MseFailure } from "@/features/playback/mse/controller";
import { PCM_SAMPLE_RATE } from "@/features/playback/mse/pcmCue";
import type { PlaybackMediaElement } from "@/features/playback/types";
import type { Pts } from "@/types/project";
import type { AudioOutput, AudioVoice } from "./audioOutput";
import type { AudioLimit, AudioTimeline } from "./audioTimeline";
import type { PcmChannels, PcmWindows } from "./pcmWindows";

/** The PCM that a playback needs in front of it before it starts: 0.5 s. */
export const START_SAMPLES = PCM_SAMPLE_RATE / 2;
/** The next window loads when less than this is ahead: 10 s. */
export const LOAD_AHEAD_SAMPLES = 10 * PCM_SAMPLE_RATE;
/** The sound that is with Web Audio in front of the position: 2 s, in chunks of 0.5 s. */
const SCHEDULED_SAMPLES = 2 * PCM_SAMPLE_RATE;
const CHUNK_SAMPLES = PCM_SAMPLE_RATE / 2;
/** The time from the start of a run to its first sample: 20 ms. */
export const RUN_LEAD_FRAMES = PCM_SAMPLE_RATE / 50;
/**
 * The least time from now to the start of a chunk: 10 ms. The context renders ahead of its clock, so a
 * chunk with less time can start late. Its end would then sound together with the next chunk.
 */
const CHUNK_LEAD_FRAMES = RUN_LEAD_FRAMES / 2;
/** The frames that a context renders at once. */
const RENDER_QUANTUM = 128;
/** How long a paused player rests at a position before it loads the PCM of a start there. */
export const REST_MILLISECONDS = 300;

/** `HTMLMediaElement.HAVE_ENOUGH_DATA`. A seek of the player needs no data. */
const HAVE_ENOUGH_DATA = 4;

/** The events of the player. They have the names and the meaning of those of a media element. */
export type AudioPlayerEvent =
  | "loadedmetadata"
  | "durationchange"
  | "seeking"
  | "seeked"
  | "timeupdate"
  | "play"
  | "playing"
  | "waiting"
  | "pause"
  | "ended";

export interface AudioPlayer extends PlaybackMediaElement {
  readonly play: () => Promise<void>;
  /** `type` is an `AudioPlayerEvent`. As on a media element, the player never sends another one. */
  readonly addEventListener: (type: string, listener: () => void) => void;
  readonly removeEventListener: (type: string, listener: () => void) => void;
  readonly setGain: (value: number) => void;
  /** True when PCM of the source came, for the rule of ADR 039. */
  readonly hasPcm: () => boolean;
  readonly destroy: () => void;
}

/** The parts of the page that the player uses. */
export interface AudioPlayerParts {
  readonly createWindows: (events: {
    readonly onChange: () => void;
    readonly onFailure: (failure: MseFailure) => void;
  }) => PcmWindows;
  readonly createOutput: (level: number, onStateChange: () => void) => AudioOutput;
  readonly requestFrame: (callback: () => void) => number;
  readonly cancelFrame: (id: number) => void;
}

export interface AudioPlayerOptions extends AudioPlayerParts {
  readonly timeline: AudioTimeline;
  readonly level: number;
  /** The Out of the segment playback that the store runs now (ADR 026), or null. */
  readonly readOut: () => Pts | null;
  /** The position is at that Out. The store then pauses the player. */
  readonly onOut: () => void;
  /** The media time of the step that holds the position, in place of a frame callback. */
  readonly onStep: (mediaTime: number) => void;
  readonly onFailure: (failure: MseFailure) => void;
}

/** A position, and the step that the page shows for it. */
interface Place {
  readonly mediaTime: number;
  readonly step: number;
}

interface Run {
  /** The frame of the context that plays `first`, or null until the first chunk is ready. */
  frame: number | null;
  readonly first: number;
  /** The first sample that is not with Web Audio. */
  next: number;
  /** The latest position that the run gave. A change of the latency does not move it back. */
  reached: number;
  limit: AudioLimit;
  readonly voices: Set<AudioVoice>;
}

interface PendingPlay {
  readonly resolve: () => void;
  readonly reject: (reason: DOMException) => void;
}

function aborted(): DOMException {
  return new DOMException("The play was interrupted.", "AbortError");
}

export function createAudioPlayer(options: AudioPlayerOptions): AudioPlayer {
  const { timeline } = options;
  const { end } = timeline;
  const events = new EventTarget();
  let level = options.level;
  let output: AudioOutput | null = null;
  let isDestroyed = false;
  let isReady = false;
  let isPaused = true;
  let isSeeking = false;
  let isWaiting = false;
  /** Counts the seeks, so the end of a seek that a later one replaced does nothing. */
  let seeks = 0;
  /** The position while no run plays. At a limit, its step is the last one in front of the limit. */
  let rest: Place = { mediaTime: 0, step: 0 };
  /** The first sample of the next run. */
  let restSample = timeline.sampleAt(0);
  let reported: number | null = null;
  let run: Run | null = null;
  let plays: PendingPlay[] = [];
  let frame: number | null = null;
  let restTimer: ReturnType<typeof setTimeout> | null = null;
  let isRested = false;

  const later = (task: () => void): void => {
    queueMicrotask(() => {
      if (!isDestroyed) {
        task();
      }
    });
  };
  // A listener can destroy the player, and nothing comes behind that.
  const emit = (type: AudioPlayerEvent): void => {
    if (!isDestroyed) {
      events.dispatchEvent(new Event(type));
    }
  };

  /**
   * The first sample that Web Audio had not rendered `latency` frames ago. With the latency of the
   * output, it is the sample that leaves the output now.
   */
  const sampleOfRun = (latency: number): number => {
    if (run === null || run.frame === null || output === null) {
      return run?.first ?? restSample;
    }
    const played = output.now() - latency - run.frame;
    return Math.min(run.first + Math.max(played, 0), run.next);
  };

  const position = (): Place => {
    if (run === null || output === null) {
      return rest;
    }
    run.reached = Math.max(run.reached, sampleOfRun(output.latency()));
    const { first, reached, limit } = run;
    if (reached === first) {
      return rest;
    }
    return reached < limit.sample
      ? {
          mediaTime: timeline.mediaTimeOf(reached),
          step: Math.min(timeline.stepOfSample(reached), limit.lastStep),
        }
      : { mediaTime: limit.mediaTime, step: limit.lastStep };
  };

  const report = (isRepeated: boolean): void => {
    const { step } = position();
    if (!isDestroyed && (isRepeated || step !== reported)) {
      reported = step;
      options.onStep(timeline.stepMediaTime(step));
    }
  };

  const onFrame = (): void => {
    frame = null;
    if (run !== null) {
      // The report can end the run, and that takes this request back.
      frame = options.requestFrame(onFrame);
      report(false);
    }
  };

  /** Ends the run, and leaves the position at `place`. The next run starts with `sample`. */
  const endRun = (place: Place, sample: number): void => {
    rest = place;
    restSample = sample;
    run?.voices.forEach((voice) => {
      voice.stop();
    });
    run = null;
    if (frame !== null) {
      options.cancelFrame(frame);
      frame = null;
    }
  };

  /** Ends the run where it is. */
  const cutRun = (): void => {
    endRun(position(), sampleOfRun(0));
  };

  const loadRest = (): void => {
    const to = Math.min(restSample + START_SAMPLES, end.sample);
    if (isRested && isPaused && restSample < to) {
      windows.load(restSample, to);
    }
  };

  const restHere = (): void => {
    if (isDestroyed) {
      return;
    }
    isRested = false;
    if (restTimer !== null) {
      clearTimeout(restTimer);
    }
    restTimer = setTimeout(() => {
      restTimer = null;
      isRested = true;
      loadRest();
    }, REST_MILLISECONDS);
  };

  /** Ends the promises of the plays that wait for their start. */
  const settlePlays = (isStarted: boolean): void => {
    const waiting = plays;
    plays = [];
    waiting.forEach((play) => {
      if (isStarted) {
        play.resolve();
      } else {
        play.reject(aborted());
      }
    });
  };

  /** The Out of a segment playback, or else the end of the source. */
  const limitNow = (): AudioLimit => {
    const out = options.readOut();
    return (out === null ? null : timeline.outAt(out)) ?? end;
  };

  const atLimit = (limit: AudioLimit): void => {
    endRun({ mediaTime: limit.mediaTime, step: limit.lastStep }, limit.sample);
    if (limit === end) {
      isPaused = true;
      // A play that starts here has nothing to play. It ended, so it did not fail.
      settlePlays(true);
      later(() => {
        report(true);
        emit("timeupdate");
        emit("pause");
        emit("ended");
      });
      return;
    }
    report(true);
    // A listener of the step can start another playback with a seek, or give this one another Out. The
    // store must not take `limit` for the Out that it has now.
    if (isDestroyed || isSeeking) {
      return;
    }
    // Two Outs can have the same sample and not the same last step, so this compares their times.
    if (limitNow().mediaTime === limit.mediaTime) {
      options.onOut();
    }
    // The store has another stop now, or none. The playback goes on.
    if (!isPaused && !isSeeking) {
      later(pump);
    }
  };

  /**
   * Plays `samples` in the run, from the frame that `startAt` gives for the clock. Returns false when it
   * gives none.
   */
  const schedule = (
    current: Run,
    sink: AudioOutput,
    samples: PcmChannels,
    startAt: (now: number) => number | null,
  ): boolean => {
    const voice = sink.prepare(samples, () => {
      current.voices.delete(voice);
      if (run === current) {
        emit("timeupdate");
        pump();
      }
    });
    const at = startAt(sink.now());
    if (at === null) {
      return false;
    }
    voice.start(at);
    current.voices.add(voice);
    return true;
  };

  /** Starts a run. Returns null when its first PCM is not there. */
  const startRun = (limit: AudioLimit): Run | null => {
    // At a resume, all samples in front of the limit can be on their way already.
    const first = Math.min(restSample, limit.sample);
    const needed = Math.min(START_SAMPLES, limit.sample - first);
    if (windows.available(first, needed, first) < needed) {
      windows.load(first, first + needed);
      if (!isWaiting) {
        isWaiting = true;
        emit("waiting");
      }
      return null;
    }
    isWaiting = false;
    run = {
      frame: null,
      first,
      next: first,
      reached: first,
      limit,
      voices: new Set(),
    };
    frame ??= options.requestFrame(onFrame);
    emit("playing");
    return run;
  };

  /** Keeps the output supplied. Each chunk that ends, all new PCM, and each play and seek call it. */
  const pump = (): void => {
    if (isPaused || isSeeking || output === null) {
      return;
    }
    const sink = output;
    const limit = limitNow();
    if (run !== null && run.next > limit.sample) {
      // The Out moved in front of sound that Web Audio has already.
      cutRun();
    }
    if (run === null && rest.mediaTime >= limit.mediaTime) {
      atLimit(limit);
      return;
    }
    const current = run ?? startRun(limit);
    if (current === null || run !== current) {
      return;
    }
    current.limit = limit;
    settlePlays(true);

    /** The frame of the next sample. The first chunk of the run sets its start. */
    const nextFrame = (now: number): number =>
      (current.frame ??= now + RUN_LEAD_FRAMES) + current.next - current.first;
    while (current.next < limit.sample) {
      const wanted = Math.min(CHUNK_SAMPLES, limit.sample - current.next);
      const count = windows.available(current.next, wanted, current.first);
      if (count === 0 || current.next - sampleOfRun(0) >= SCHEDULED_SAMPLES) {
        break;
      }
      const isInTime = schedule(
        current,
        sink,
        windows.read(current.next, count, current.first),
        (now) => {
          const at = nextFrame(now);
          return at - now < CHUNK_LEAD_FRAMES ? null : at;
        },
      );
      if (!isInTime) {
        break;
      }
      current.next += count;
    }

    if (current.voices.size === 0) {
      // Web Audio has rendered all samples of the run. Their sound can still be on its way.
      const now = sink.now();
      const missing = nextFrame(now) + sink.latency() - now;
      if (missing > 0) {
        const silence = new Float32Array(missing + RENDER_QUANTUM);
        schedule(current, sink, [silence], (at) => at);
      } else if (current.next === limit.sample) {
        atLimit(limit);
        return;
      } else {
        // The PCM came too late, so the run ends behind its last sample.
        report(false);
        if (run === current) {
          cutRun();
          pump();
        }
        return;
      }
    }
    const here = sampleOfRun(0);
    windows.load(here, Math.min(here + LOAD_AHEAD_SAMPLES, limit.sample));
  };

  const seekTo = (mediaTime: number): void => {
    const target = Math.min(Math.max(mediaTime, 0), end.mediaTime);
    const step = Math.min(timeline.stepAt(target), end.lastStep);
    endRun({ mediaTime: target, step }, timeline.sampleAt(target));
    isSeeking = true;
    // The `seeked` event says that nothing waits for data, so a start behind it that waits says so again.
    isWaiting = false;
    const seek = ++seeks;
    later(() => {
      if (seek !== seeks) {
        return;
      }
      emit("seeking");
      if (seek !== seeks) {
        return;
      }
      isSeeking = false;
      report(true);
      emit("timeupdate");
      emit("seeked");
      // The `play` event of a play that followed the seek comes first.
      later(pump);
    });
    restHere();
  };

  const windows = options.createWindows({
    onChange: () => {
      pump();
      loadRest();
    },
    onFailure: (failure) => {
      // The page stays at the step on screen when the preview stops, so that step must be the one of the
      // position. A listener of the report can destroy the player.
      if (!isSeeking) {
        report(false);
      }
      if (!isDestroyed) {
        options.onFailure(failure);
      }
    },
  });

  later(() => {
    isReady = true;
    emit("durationchange");
    emit("loadedmetadata");
    if (!isSeeking) {
      report(true);
    }
    restHere();
  });

  return {
    play: () => {
      if (isDestroyed) {
        return Promise.reject(aborted());
      }
      try {
        output ??= options.createOutput(level, () => {
          if (!isPaused) {
            output?.resume();
          }
        });
      } catch (error) {
        return Promise.reject(
          error instanceof Error ? error : new Error(String(error)),
        );
      }
      // The start of the context needs the gesture of the user, so it does not wait for a microtask.
      output.resume();
      if (isPaused) {
        isPaused = false;
        later(() => {
          emit("play");
        });
        if (!isSeeking && rest.mediaTime >= end.mediaTime) {
          seekTo(0);
        }
      }
      const started = new Promise<void>((resolve, reject) => {
        plays.push({ resolve, reject });
      });
      // The store writes the Out of a segment playback behind this call (ADR 026).
      later(pump);
      return started;
    },
    pause: () => {
      if (isPaused) {
        return;
      }
      isPaused = true;
      isWaiting = false;
      cutRun();
      settlePlays(false);
      later(() => {
        if (isPaused && !isSeeking) {
          report(true);
        }
        emit("timeupdate");
        emit("pause");
      });
      restHere();
    },
    get currentTime() {
      return position().mediaTime;
    },
    set currentTime(mediaTime: number) {
      if (!Number.isFinite(mediaTime)) {
        throw new TypeError("The position is not a finite number.");
      }
      if (!isDestroyed) {
        seekTo(mediaTime);
      }
    },
    get duration() {
      return end.mediaTime;
    },
    get readyState() {
      return isReady ? HAVE_ENOUGH_DATA : 0;
    },
    get seeking() {
      return isSeeking;
    },
    get paused() {
      return isPaused;
    },
    get ended() {
      return position().mediaTime >= end.mediaTime;
    },
    addEventListener: (type, listener) => {
      events.addEventListener(type, listener);
    },
    removeEventListener: (type, listener) => {
      events.removeEventListener(type, listener);
    },
    setGain: (value) => {
      level = value;
      output?.setGain(value);
    },
    hasPcm: () => windows.hasPcm(),
    destroy: () => {
      if (isDestroyed) {
        return;
      }
      isDestroyed = true;
      cutRun();
      isPaused = true;
      if (restTimer !== null) {
        clearTimeout(restTimer);
      }
      windows.destroy();
      output?.close();
      settlePlays(false);
    },
  };
}
