/**
 * Imports files as clips of the sequence (ADR 052).
 *
 * Each file goes through the import of the media store (probe, asset grant, revision), one after
 * another, so the latest-request rule of that store never drops a file of the same request. Each
 * imported file becomes one clip, inserted at the junction of the request in the order of the
 * paths. The first clip of an empty sequence becomes the attached clip, so the preview shows it.
 */

import { toSequenceSource } from "@/features/media/sequenceSource";
import { mediaStore, type MediaStore } from "@/features/media/store";
import { ImportMediaError, type ImportMediaResult } from "@/features/media/types";
import { clipOfOtherKind } from "@/features/timeline/sequence";
import { timelineStore, type TimelineStore } from "@/features/timeline/store";
import { buildVirtualTimeline } from "@/features/timeline/virtualTime";
import type { Clip } from "@/types/project";

/** One clip that a request added, with the answer of `import_media` of its file. */
export interface ImportedClip {
  readonly clip: Clip;
  /**
   * The answer of `import_media` at this import: its path, size, time and fingerprint. The media
   * store can keep the facts of an earlier import of the same source (ADR 072), and this answer
   * does not change them.
   */
  readonly answer: ImportMediaResult;
}

/** What one request of `importClips` did, at the end of its turn in the line of the imports. */
export interface ImportClipsReport {
  /** True when the sequence had no clip at the start of the turn of the request (ADR 089). */
  readonly startedEmpty: boolean;
  /** The clips that joined the sequence, in the order of the import. */
  readonly added: readonly ImportedClip[];
}

/** The parts of an import for an MCP client (ADR 121), which the user did not start. */
export interface ClientImport {
  /** The folder that must hold each file. The backend tests it again when it opens the file. */
  readonly inputRoot: string;
  /**
   * True while the request can still change the project. The import tests it before each file, when the
   * answer of the file comes, and directly before its clip joins. After false, it imports nothing more.
   */
  readonly admits: () => boolean;
  /** Gets the last failure before `onReport`. The media store does not keep it, so no notice shows. */
  readonly onFailure: (error: ImportMediaError) => void;
}

/** Dependencies of `importClips`. All but `onReport` and `client` are for tests. */
export interface ImportClipsDependencies {
  /** Set for an import for an MCP client. */
  readonly client?: ClientImport;
  readonly media?: MediaStore;
  readonly timeline?: TimelineStore;
  /** Makes a clip identifier. Defaults to a random UUID. */
  readonly generateClipId?: () => string;
  /**
   * Gets the report of the request at the end of its turn, in the same step as the last change of
   * the import, before a later turn starts. The match of ADR 089 reads it.
   */
  readonly onReport?: (report: ImportClipsReport) => void;
}

/** Makes a clip identifier. Clip identifiers are never used again (ADR 052). */
export function generateClipId(): string {
  return `clip-${crypto.randomUUID()}`;
}

/**
 * Imports `paths` and inserts one clip for each file that imports, from junction `index`, or at
 * the end when `index` is null or past the end. A file that fails to import reports its error in
 * the media store, and the next files still import. Two more kinds of files do not join the
 * sequence:
 *
 * - An audio source next to a video, or a video next to an audio source (ADR 109), reports
 *   `audioNextToVideo` or `videoNextToAudio`, and the media store does not take it. The test reads the
 *   clips when the answer of the import comes, because the sequence can change while the file imports.
 * - A source with no extent next to another clip (ADR 052), or one that gives the sequence a time
 *   outside the range of a PTS (ADR 002), reports `sourceExtentUnknown`.
 *
 * The request runs as one turn in the line of the imports (`runInImportLine`). When the sequence
 * got a new generation while the request waited, as after the open of a project, the clips go at
 * the end, whatever `index` was (ADR 072, "One Open action"): the junction named a place in the
 * sequence before.
 *
 * @returns The clips that joined the sequence, in sequence order.
 */
export function importClips(
  paths: readonly string[],
  index: number | null = null,
  dependencies: ImportClipsDependencies = {},
): Promise<Clip[]> {
  const timeline = dependencies.timeline ?? timelineStore;
  const requested = timeline.getState().generation;
  // One import at a time: the media store keeps only the latest request, so a second request
  // that started during the first one would drop the file of the first one with no error.
  return runInImportLine(() =>
    importClipsNow(
      paths,
      timeline.getState().generation === requested ? index : null,
      dependencies,
    ),
  );
}

/**
 * Runs `task` as one turn in the line of the imports (ADR 052, ADR 072). The turn starts when each
 * earlier turn ended, and each later turn, such as a later import, waits for the end of this one.
 * A task that fails ends its turn too, and its promise rejects with the failure.
 */
export function runInImportLine<T>(task: () => Promise<T>): Promise<T> {
  const run = queue.then(task);
  queue = run.catch(() => undefined);
  return run;
}

let queue: Promise<unknown> = Promise.resolve();

/**
 * Check the kind before the media store accepts the source (ADR 109). For a client append, also
 * check that the entire timeline fits in its time base (ADR 109). Accepting a file resets the
 * user's stream choice even if insertion fails.
 */
function refusalBeforeImport(
  file: ImportMediaResult,
  timeline: TimelineStore,
  client: ClientImport | undefined,
): ImportMediaError | null {
  const source = toSequenceSource(file);
  if (source === null) {
    return client === undefined ? null : new ImportMediaError({ code: "unknown" });
  }
  const { clips, sequenceSources, browserDurations } = timeline.getState();
  const sources = new Map(Object.entries(sequenceSources));
  if (client === undefined || !sources.has(source.id)) {
    sources.set(source.id, source);
  }
  const joined = [...clips, { id: "", sourceId: source.id }];
  if (clipOfOtherKind(joined, sources) !== undefined) {
    return new ImportMediaError({
      code: source.audioOnly === true ? "audioNextToVideo" : "videoNextToAudio",
    });
  }
  if (
    client !== undefined &&
    buildVirtualTimeline(joined, sources, new Map(Object.entries(browserDurations))) ===
      null
  ) {
    return new ImportMediaError({ code: "sourceExtentUnknown" });
  }
  return null;
}

async function importClipsNow(
  paths: readonly string[],
  index: number | null,
  dependencies: ImportClipsDependencies,
): Promise<Clip[]> {
  const media = dependencies.media ?? mediaStore;
  const timeline = dependencies.timeline ?? timelineStore;
  const generateId = dependencies.generateClipId ?? generateClipId;
  const { client } = dependencies;
  const isClosed = () => client?.admits() === false;
  const added: ImportedClip[] = [];
  const startedEmpty = timeline.getState().clips.length === 0;
  let at = index;
  // The next import clears the error of a failed file, so the last failure shows again at the end.
  let failure: ImportMediaError | null = null;
  for (const path of paths) {
    if (isClosed()) {
      break;
    }
    // The answer of `import_media` of this import. The store can answer with the facts of an
    // earlier import of the same source.
    const fresh: { answer: ImportMediaResult | null } = { answer: null };
    const result: ImportMediaResult | null = await media.getState().importPath(path, {
      ...(client === undefined ? {} : { inputRoot: client.inputRoot }),
      onAnswer: (answer) => {
        fresh.answer = answer;
      },
      refuse: (file) =>
        isClosed()
          ? new ImportMediaError({ code: "unknown" })
          : refusalBeforeImport(file, timeline, client),
    });
    if (result === null) {
      failure = media.getState().error ?? failure;
      continue;
    }
    const source = toSequenceSource(result);
    if (source === null) {
      continue;
    }
    if (isClosed()) {
      break;
    }
    const state = timeline.getState();
    const position =
      at === null || at < 0 || at > state.clips.length ? state.clips.length : at;
    const clip: Clip = { id: generateId(), sourceId: source.id };
    const wasEmpty = state.clips.length === 0;
    if (!state.insertClips(position, [clip], [source])) {
      // `refuse` tested the kind of the source, so the extent is the reason.
      failure = new ImportMediaError({ code: "sourceExtentUnknown" });
      media.getState().reportError(failure);
      continue;
    }
    if (wasEmpty) {
      timeline.getState().setAttachedClip(clip.id);
    }
    added.push({ clip, answer: fresh.answer ?? result });
    at = position + 1;
  }
  if (failure !== null && client !== undefined) {
    media.getState().dismissError(failure);
    client.onFailure(failure);
  } else if (failure !== null && media.getState().error === null) {
    media.getState().reportError(failure);
  }
  dependencies.onReport?.({ startedEmpty, added });
  return added.map((item) => item.clip);
}
