/** The value of `get_waveform`: the levels of a range of an envelope that is ready (ADR 056). */

import { codeToDbfs } from "@/features/waveform/envelopeRender";
import { WAVEFORM_BUCKET_RATE } from "@/features/waveform/types";
import { clipAudioOf, envelopeOf, type McpProjectStores } from "./stores";
import type {
  GetWaveformRequest,
  McpProjectVersion,
  McpReadResult,
  McpWaveform,
  McpWaveformBucket,
} from "./types";

/** The length of one bucket of the envelope. */
const BUCKET_MS = 1000 / WAVEFORM_BUCKET_RATE;

/** The level of a code. Code 0 is silence, which has no level. */
const levelOf = (code: number): number | null => (code === 0 ? null : codeToDbfs(code));

/**
 * Reads a range of the envelope of the effective audio of one clip. It never starts a job.
 *
 * The page keeps one envelope for each source and drops it when the effective stream changes (ADR 070),
 * so an envelope that is ready is the envelope of the stream that the value names.
 */
export function readWaveform(
  stores: McpProjectStores,
  version: McpProjectVersion,
  request: GetWaveformRequest,
): McpReadResult<McpWaveform> {
  const audio = clipAudioOf(stores, request.clipId);
  if (audio === null) {
    return { ok: false, error: "clipNotFound" };
  }
  if (audio.stream === null) {
    return { ok: false, error: "noAudio" };
  }
  const { phase, flags, buffer } = envelopeOf(stores, audio.sourceId);
  if (phase === "running") {
    return { ok: false, error: "waveformNotReady" };
  }
  if (phase === "failed") {
    return { ok: false, error: "waveformFailed" };
  }
  if (phase !== "ready" || buffer === undefined) {
    return { ok: false, error: "waveformUnavailable" };
  }

  const first = Math.floor(request.startMs / BUCKET_MS);
  if (first >= buffer.length) {
    return { ok: false, error: "rangeOutOfBounds" };
  }
  const end = Math.min(
    buffer.length,
    Math.ceil((request.startMs + request.durationMs) / BUCKET_MS),
  );
  const span = end - first;
  // A bucket of the result has at least one bucket of the envelope.
  const count = Math.min(request.buckets, span);
  const boundary = (index: number) => first + Math.floor((index * span) / count);
  const buckets = Array.from({ length: count }, (_, index): McpWaveformBucket => {
    const from = boundary(index);
    const to = boundary(index + 1);
    const { peak, rms } = buffer.maxRange(from, to);
    return {
      startMs: from * BUCKET_MS,
      endMs: to * BUCKET_MS,
      peakDbfs: levelOf(peak),
      rmsDbfs: levelOf(rms),
    };
  });
  return {
    ok: true,
    value: {
      ...version,
      clipId: request.clipId,
      audioStreamIndex: audio.stream.index,
      startMs: first * BUCKET_MS,
      endMs: end * BUCKET_MS,
      lengthMs: buffer.length * BUCKET_MS,
      flags: { ...flags },
      buckets,
    },
  };
}
