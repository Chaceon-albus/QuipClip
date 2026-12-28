/**
 * The Web Audio output of the player of an audio source (ADR 109).
 *
 * One `AudioContext` serves all players of the page. So the first player starts it in the gesture of
 * the user, and the player of the next clip does not have to wait for a device. Its rate is the rate of
 * the PCM, so a sample of the PCM is one frame of the context, and all times here are whole frames.
 */

import { PCM_SAMPLE_RATE } from "@/features/playback/mse/pcmCue";
import type { PcmChannels } from "./pcmWindows";

/** A sound that is ready to play. */
export interface AudioVoice {
  /** Plays it from the frame `at`. */
  readonly start: (at: number) => void;
  /** Ends a sound that started. */
  readonly stop: () => void;
}

export interface AudioOutput {
  /** The clock: the next frame that the context renders. */
  readonly now: () => number;
  /** The frames from the clock back to the sound that leaves the output, as the web view reports it. */
  readonly latency: () => number;
  /**
   * Copies `samples` for one sound. The copy takes time, so the caller reads the clock behind it.
   * `onEnded` runs when the context has rendered the last sample, and it does not run after `stop`. The
   * event does not come from a timer, so a hidden window gets it too.
   */
  readonly prepare: (samples: PcmChannels, onEnded: () => void) => AudioVoice;
  /** Asks a context that does not run to run. */
  readonly resume: () => void;
  readonly setGain: (value: number) => void;
  readonly close: () => void;
}

let shared: AudioContext | null = null;

/** The frames of a latency. A web view can report none, or no number at first. */
function framesOf(seconds: number | undefined): number {
  return typeof seconds === "number" && seconds > 0 ? seconds * PCM_SAMPLE_RATE : 0;
}

/**
 * Creates the output of one player. It throws when the web view gives no `AudioContext`.
 *
 * @param level The gain, from 0 for silence to 1 for the level of the source.
 * @param onStateChange Runs when the context starts or stops, as when the system takes the audio away.
 */
export function createAudioOutput(
  level: number,
  onStateChange: () => void,
): AudioOutput {
  const context = (shared ??= new AudioContext({ sampleRate: PCM_SAMPLE_RATE }));
  const gain = context.createGain();
  gain.gain.value = level;
  gain.connect(context.destination);
  context.addEventListener("statechange", onStateChange);
  return {
    now: () => Math.round(context.currentTime * PCM_SAMPLE_RATE),
    latency: () =>
      Math.round(framesOf(context.baseLatency) + framesOf(context.outputLatency)),
    prepare: (samples, onEnded) => {
      const buffer = context.createBuffer(
        samples.length,
        samples[0].length,
        PCM_SAMPLE_RATE,
      );
      samples.forEach((channel, index) => {
        buffer.copyToChannel(channel, index);
      });
      const node = context.createBufferSource();
      node.buffer = buffer;
      node.onended = onEnded;
      return {
        start: (at) => {
          node.connect(gain);
          node.start(at / PCM_SAMPLE_RATE);
        },
        stop: () => {
          node.onended = null;
          node.stop();
          node.disconnect();
        },
      };
    },
    resume: () => {
      // WebKit has the state `interrupted`, which the TypeScript library does not list, when the
      // system takes the audio away. A resume then waits for the end of the interruption.
      const state: string = context.state;
      if (state === "suspended" || state === "interrupted") {
        context.resume().catch(() => undefined);
      }
    },
    setGain: (value) => {
      gain.gain.value = value;
    },
    close: () => {
      context.removeEventListener("statechange", onStateChange);
      gain.disconnect();
    },
  };
}
