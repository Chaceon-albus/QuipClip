/**
 * The picture size that an export with the preset value `source` writes, for the summary of the
 * setup step (ADR 104).
 *
 * The page knows the size at the start of each file. The marked parts can have another one, and only
 * the export knows its rules for that (ADR 101). So Rust answers from the preparation of the export
 * (`read_output_size`). That read takes time, so the step shows the size that the page knows until
 * an answer comes. A read that fails changes nothing, and the step does not show it.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type { LoudnessScope } from "@/features/loudness/types";
import type { Preset } from "@/features/settings/types";
import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import type { ExportStreams } from "./types";

export interface OutputSize {
  readonly width: number;
  readonly height: number;
}

/** The fields of the export request that the read gets, as the measurement of loudness gets them. */
export type OutputSizeRequest = Pick<
  LoudnessScope,
  "sources" | "pieces" | "segmentCount" | "preset"
>;

export interface OutputSizeState {
  /**
   * The answers by `outputSizeKey`. Null is an answer too: the export writes the size that the page
   * knows.
   */
  readonly answers: ReadonlyMap<string, OutputSize | null>;
}

export interface OutputSizeReader {
  readonly store: StoreApi<OutputSizeState>;
  /**
   * Read the size for `request`, or stop with null. A request with the key of the one before changes
   * nothing, and a request with an answer starts no read. Another request makes the running read
   * old: Rust gets a stop, and the answer does not count. Null also forgets each answer for a file
   * without a revision.
   */
  follow(request: OutputSizeRequest | null): void;
}

export interface OutputSizeReaderOptions {
  readonly invoke?: InvokeFn;
  /** The clock of the request numbers, in milliseconds since the Unix epoch. */
  readonly now?: () => number;
  /** Reports a read or a stop that failed. */
  readonly onBackgroundError?: (error: unknown) => void;
}

/** The most answers that the reader keeps. The oldest one leaves first. */
const MOST_ANSWERS = 50;

/**
 * What the size depends on: the files with their revisions, and the pieces. The id of a source is only
 * a name in the request, and it can change for the same file. The audio streams do not count, and all
 * presets with the value `source` give one size.
 */
export function outputSizeKey(request: OutputSizeRequest): string {
  const ids = request.sources.map(({ id }) => id);
  return JSON.stringify([
    request.sources.map(({ path, expectedRevision }) => [
      path,
      expectedRevision ?? null,
    ]),
    request.pieces.map(({ sourceId, inPts, outPts }) => [
      ids.indexOf(sourceId),
      inPts,
      outPts,
    ]),
  ]);
}

/** The reply of `read_output_size`. Throws for one of the wrong shape. */
function parseOutputSize(reply: unknown): OutputSize | null {
  if (reply === null) {
    return null;
  }
  const { w, h } = reply as { w?: unknown; h?: unknown };
  const isSide = (side: unknown): side is number =>
    Number.isSafeInteger(side) && (side as number) > 0;
  if (!isSide(w) || !isSide(h)) {
    throw new Error("the reply of read_output_size has the wrong shape");
  }
  return { width: w, height: h };
}

export function createOutputSizeReader(
  options: OutputSizeReaderOptions = {},
): OutputSizeReader {
  const { invoke, now = Date.now } = options;
  const report =
    options.onBackgroundError ??
    ((error: unknown) => {
      console.warn("export: the output size was not read", error);
    });
  const store = createStore<OutputSizeState>()(() => ({ answers: new Map() }));
  let lastSequence = 0;
  const nextSequence = (): number => {
    lastSequence = Math.max(Math.floor(now() * 1000), lastSequence + 1);
    return lastSequence;
  };
  let followed: string | null = null;
  // The read whose answer counts.
  let running: symbol | null = null;
  // The keys whose read failed since the reader followed nothing.
  const failed = new Set<string>();
  // The keys with an answer for a file that has no revision, so its content can change unseen.
  const unsure = new Set<string>();

  const read = async (request: OutputSizeRequest, key: string): Promise<void> => {
    const own = Symbol(key);
    running = own;
    try {
      const { sources, pieces, segmentCount, preset } = request;
      const reply = await invokeCommand<unknown>(
        BACKEND_COMMANDS.READ_OUTPUT_SIZE,
        {
          request: {
            sources,
            pieces,
            segmentCount,
            preset,
            sequence: nextSequence(),
          },
        },
        invoke,
      );
      if (running !== own) {
        return;
      }
      const answers = [
        ...store.getState().answers,
        [key, parseOutputSize(reply)] as const,
      ];
      running = null;
      if (sources.some(({ expectedRevision }) => !expectedRevision)) {
        unsure.add(key);
      }
      store.setState({ answers: new Map(answers.slice(-MOST_ANSWERS)) });
    } catch (error) {
      if (running === own) {
        running = null;
        failed.add(key);
        report(error);
      }
    }
  };

  return {
    store,
    follow(request) {
      const key = request === null ? null : outputSizeKey(request);
      if (key === followed) {
        return;
      }
      followed = key;
      if (running !== null) {
        running = null;
        invokeCommand(
          BACKEND_COMMANDS.STOP_OUTPUT_SIZE,
          { sequence: nextSequence() },
          invoke,
        ).catch(report);
      }
      if (request === null || key === null) {
        failed.clear();
        if (unsure.size > 0) {
          const { answers } = store.getState();
          store.setState({
            answers: new Map(
              [...answers].filter(([answered]) => !unsure.has(answered)),
            ),
          });
          unsure.clear();
        }
        return;
      }
      if (!store.getState().answers.has(key) && !failed.has(key)) {
        void read(request, key);
      }
    },
  };
}

/** What decides whether the setup step needs the size. */
export interface OutputSizeNeed {
  readonly showsSetup: boolean;
  readonly streams: ExportStreams;
  /** The preset, or null when the step has none that can export. */
  readonly preset: Pick<Preset, "resolution"> | null;
  /** True while an export runs. The read gives way to it. */
  readonly exportRunLive: boolean;
}

export function needsOutputSize(need: OutputSizeNeed): boolean {
  return (
    need.showsSetup &&
    need.streams !== "audioOnly" &&
    need.preset?.resolution === "source" &&
    !need.exportRunLive
  );
}

/** `source` with the picture size `size`, when there is one. */
export function withOutputSize<Source extends OutputSize>(
  source: Source | null,
  size: OutputSize | null,
): Source | null {
  return source === null || size === null ? source : { ...source, ...size };
}
