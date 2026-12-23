/**
 * The changes of subtitles that no file has (ADR 095, "The changes that no file has").
 *
 * The state of a subtitle is its text, or that the user deleted it. A subtitle has a change that no
 * file has when its state is neither the one of the recognition or of the import, nor one that counts
 * as written. That is the state that the last export of the subtitle wrote, and at times also an older
 * one (`writtenStatesAfter`). Subtitles with no cue left have no such change, because a file could hold
 * nothing of them.
 *
 * The rule compares a result with the first result of its chain of edits (`firstResultOf`) and with the
 * states that the exports wrote. It reads no record of the edits, so an Undo and a Redo need no rule of
 * their own.
 *
 * An edit changes no time (`editSubtitle`), so the cues of a result are cues of its first result, in
 * the same order and with the same starts. A start names one subtitle in the chain.
 *
 * The store keeps the states that the exports wrote (`createRecognitionResultStore`). The module has no
 * React, DOM or store dependency.
 */

import type { ImportMediaResult } from "@/features/media/types";
import type { Clip } from "@/types/project";
import type { RecognitionCue } from "../recognition/types";
import { firstResultOf } from "./number";
import { recognizedFileKey } from "./result";
import type { SpeechRecognitionResult } from "./types";

/** The state of a subtitle: its text, or null when the user deleted it. */
export type SubtitleState = string | null;

/**
 * The states that count as written, for each subtitle of one chain, by the start of the subtitle. A
 * subtitle that no export wrote is not in the map.
 */
export type WrittenStates = ReadonlyMap<number, readonly SubtitleState[]>;

/** The changes of one chain that no file has: the state of each such subtitle, by its start. */
export type SubtitleChanges = ReadonlyMap<number, SubtitleState>;

/** The subtitles that an export wrote to its file, from the moment when it made its cues. */
export interface ExportedSubtitles {
  /** The result that gave the cues. */
  readonly result: SpeechRecognitionResult;
  /**
   * The cues of the first result of `result` that the file covers. The file covers a deleted subtitle
   * too, when it would hold it without the deletion. Null covers all subtitles.
   */
  readonly covered: ReadonlySet<RecognitionCue> | null;
}

/** The subtitles with changes that no file has, of the videos on the timeline. */
export interface UnexportedSubtitles {
  /** The number of the videos that have such changes. */
  readonly videos: number;
  /**
   * The changes of each chain that has some, by its first result (`firstResultOf`). One video has more
   * than one such chain when more than one of its audio tracks has changes.
   */
  readonly changes: ReadonlyMap<SpeechRecognitionResult, SubtitleChanges>;
}

/** No video has changes that no file has. */
export const NO_UNEXPORTED_SUBTITLES: UnexportedSubtitles = {
  videos: 0,
  changes: new Map(),
};

/**
 * True when a prompt that counted `listed` also covers `next`: it counted each change of `next`. So an
 * Undo of a change after the prompt needs no new prompt. A change that the prompt did not count needs
 * one, also when the subtitle had another change then.
 */
export function areSubtitlesListed(
  next: UnexportedSubtitles,
  listed: UnexportedSubtitles,
): boolean {
  return [...next.changes].every(([first, changes]) => {
    const counted = listed.changes.get(first);
    return [...changes].every(([start, state]) => counted?.get(start) === state);
  });
}

/** Each cue of the first result of `result`, with the state that the subtitle has in `result`. */
function* statesOf(
  result: SpeechRecognitionResult,
): Generator<readonly [RecognitionCue, SubtitleState]> {
  let at = 0;
  for (const cue of firstResultOf(result).cues) {
    const now = result.cues[at];
    if (now !== undefined && now.startMs === cue.startMs) {
      at += 1;
      yield [cue, now.text];
    } else {
      yield [cue, null];
    }
  }
}

/** The changes of `result` that no file has. See the module comment. */
export function unexportedChangesOf(
  result: SpeechRecognitionResult,
  written: WrittenStates | undefined,
): SubtitleChanges {
  const changes = new Map<number, SubtitleState>();
  if (result === firstResultOf(result) || result.cues.length === 0) {
    return changes;
  }
  for (const [cue, state] of statesOf(result)) {
    const isWritten = written?.get(cue.startMs)?.includes(state) === true;
    if (state !== cue.text && !isWritten) {
      changes.set(cue.startMs, state);
    }
  }
  return changes;
}

/**
 * The written states of a chain after an export wrote its file. `now` is the result that the store
 * holds for the same audio at that moment, or null when it holds none. When it is a result of another
 * chain, a recognition or an import replaced this one, and its states have no use any more.
 *
 * The file has the states of the moment when the export made its cues. An Undo or a Redo can come
 * after that moment, while the save dialog of the subtitle window is open. When a subtitle then has
 * another state than the file, and that state counted as written before, it still counts. So the end of
 * an export makes no change that no file has, and a prompt stays right when an export ends after it.
 */
export function writtenStatesAfter(
  written: WrittenStates | undefined,
  { result, covered }: ExportedSubtitles,
  now: SpeechRecognitionResult | null,
): WrittenStates {
  const next = new Map(written);
  const statesNow = new Map(now === null ? [] : statesOf(now));
  for (const [cue, state] of statesOf(result)) {
    if (covered === null || covered.has(cue)) {
      const before = written?.get(cue.startMs) ?? [];
      next.set(cue.startMs, [
        state,
        ...before.filter((older) => older !== state && older === statesNow.get(cue)),
      ]);
    }
  }
  return next;
}

/** The facts of the stores that decide which videos count. */
export interface UnexportedSubtitlesFacts {
  /** The clips of the timeline. A video that is not on it does not count. */
  readonly clips: readonly Pick<Clip, "sourceId">[];
  /** The imported media of the sources, by source ID. */
  readonly sources: Readonly<
    Record<string, Pick<ImportMediaResult, "path" | "size" | "mtime"> | undefined>
  >;
  /** The result of each recognized audio, by its key (`recognizedAudioKey`). */
  readonly results: ReadonlyMap<string, SpeechRecognitionResult>;
  /** The changes of a result that no file has (`unexportedChangesOf`). */
  readonly changesOf: (result: SpeechRecognitionResult) => SubtitleChanges;
}

/**
 * The videos on the timeline whose subtitles have changes that no file has. A video is one revision of
 * a file, so two sources of it count once. The subtitles of each of its audio tracks count, also of a
 * track that the user does not use now.
 */
export function unexportedSubtitlesOf({
  clips,
  sources,
  results,
  changesOf,
}: UnexportedSubtitlesFacts): UnexportedSubtitles {
  const changed = [...results]
    .map(([key, result]) => ({ key, result, changes: changesOf(result) }))
    .filter(({ changes }) => changes.size > 0);
  if (changed.length === 0) {
    return NO_UNEXPORTED_SUBTITLES;
  }
  const files = new Set<string>();
  for (const { sourceId } of clips) {
    const media = sources[sourceId];
    if (media !== undefined) {
      files.add(recognizedFileKey(media));
    }
  }
  const byVideo = [...files]
    .map((file) => changed.filter(({ key }) => key.startsWith(file)))
    .filter((ofVideo) => ofVideo.length > 0);
  return {
    videos: byVideo.length,
    changes: new Map(
      byVideo
        .flat()
        .map(({ result, changes }) => [firstResultOf(result), changes] as const),
    ),
  };
}
