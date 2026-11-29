/**
 * The Web Audio output of the scrub cue of a MediaSource source (ADR 046): an `AudioContext`
 * with a gain node that the Mute toggle and the volume slider set (`previewCueGain`).
 */

import { PCM_SAMPLE_RATE, type CueAudioOutput } from "./pcmCue";

/**
 * Creates the output. The cue calls it at the first pointer or key gesture, or at the first
 * burst, which a drag can request outside a gesture.
 *
 * @param level The gain of the bursts, from 0 for silence to 1 for the level of the source.
 * @param onState Receives the state of the context at the start and at each change, for the
 *   trace of ADR 077.
 */
export function createWebAudioOutput(
  level: number,
  onState?: (state: string) => void,
): CueAudioOutput {
  const context = new AudioContext();
  const gain = context.createGain();
  gain.gain.value = level;
  gain.connect(context.destination);
  if (onState !== undefined) {
    onState(context.state);
    context.onstatechange = () => {
      onState(context.state);
    };
  }
  /**
   * Asks a context that does not run to run. A context that starts outside a user gesture stays
   * `suspended` until it resumes. WebKit also gives the state `interrupted`, which the
   * TypeScript library does not list, when the system takes the audio away. A resume then
   * waits for the end of the interruption, so it does no harm.
   */
  const resumeIfStopped = (): void => {
    const state: string = context.state;
    if (state === "suspended" || state === "interrupted") {
      context.resume().catch(() => undefined);
    }
  };
  return {
    currentTime: () => context.currentTime,
    play: (samples, when) => {
      resumeIfStopped();
      const buffer = context.createBuffer(
        1,
        Math.max(1, samples.length),
        PCM_SAMPLE_RATE,
      );
      buffer.copyToChannel(samples, 0);
      const node = context.createBufferSource();
      node.buffer = buffer;
      node.connect(gain);
      node.start(when);
      return {
        stop: (at) => {
          try {
            node.stop(at);
          } catch {
            // The node has ended.
          }
        },
      };
    },
    resume: resumeIfStopped,
    setGain: (value) => {
      gain.gain.value = value;
    },
    close: () => {
      context.close().catch(() => undefined);
    },
  };
}
