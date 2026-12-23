/**
 * The changes of subtitles that no file has (ADR 095, "The changes that no file has"): the rule for one
 * result after edits, Undo, Redo and exports, and the videos that count.
 */

import { describe, expect, it, vi } from "vitest";
import { createTimelineStore } from "@/features/timeline/store";
import type { SequenceSource } from "@/features/timeline/sequence";
import type { Pts, TickCount } from "@/types/project";
import { editSubtitle } from "./edit";
import { recognizedAudioKey, recognizedFileKey, type RecognizedMedia } from "./result";
import { createRecognitionResultStore, installRecognitionResultRemoval } from "./store";
import type { SpeechRecognitionResult } from "./types";
import {
  areSubtitlesListed,
  NO_UNEXPORTED_SUBTITLES,
  unexportedSubtitlesOf,
  type SubtitleChanges,
  type SubtitleState,
  type UnexportedSubtitles,
} from "./unexported";

const pts = (value: string) => value as Pts;

const CUES = [
  { startMs: 0, endMs: 1000, text: "one" },
  { startMs: 1000, endMs: 2000, text: "two" },
  { startMs: 5000, endMs: 6000, text: "three" },
];

function resultOf(audioKey = "key"): SpeechRecognitionResult {
  return {
    engine: "appleSpeech",
    language: "en",
    audioKey,
    videoStartPts: pts("0"),
    videoTimeBase: { n: 1, d: 1000 },
    cues: CUES,
  };
}

const SOURCE: SequenceSource = {
  id: "A",
  videoTimeBase: { n: 1, d: 1000 },
  videoStartPts: pts("0"),
  videoEndPts: pts("10000"),
  videoDurationTicks: "10000" as TickCount,
  approximateDurationSeconds: 10,
};

/** A store with one result, whose edits are steps of a timeline. */
function editing() {
  const timeline = createTimelineStore();
  timeline.getState().loadSequence([{ id: "a1", sourceId: "A" }], [SOURCE], []);
  const store = createRecognitionResultStore(timeline);
  installRecognitionResultRemoval(store, timeline);
  const first = resultOf();
  store.getState().keep(first, 0);
  const now = (): SpeechRecognitionResult => {
    const result = store.getState().results.get("key");
    if (result === undefined) {
      throw new Error("no result");
    }
    return result;
  };
  return {
    store,
    timeline,
    first,
    now,
    /** Gives the cue `index` of `CUES` the text, or deletes it with null. */
    edit: (index: number, text: string | null): void => {
      const edit = editSubtitle(now(), CUES[index], text);
      if (edit.kind !== "edited") {
        throw new Error(edit.kind);
      }
      expect(store.getState().edit(now(), edit.result)).toBe(true);
    },
    undo: () => {
      timeline.getState().undo();
    },
    redo: () => {
      timeline.getState().redo();
    },
    /** An export of Original video that wrote its file. */
    exportAll: () => {
      store.getState().noteExport([{ result: now(), covered: null }]);
    },
    /** An export of Edited video that wrote its file, with the cues `indexes` of the first result. */
    exportEdited: (...indexes: number[]) => {
      const covered = new Set(indexes.map((index) => first.cues[index]));
      store.getState().noteExport([{ result: now(), covered }]);
    },
    /** Makes the cues of an export of Original video, and gives the function that ends it. */
    startExport: () => {
      const exported = [{ result: now(), covered: null }];
      return () => {
        store.getState().noteExport(exported);
      };
    },
    hasChanges: () => store.getState().unexportedChanges(now()).size > 0,
    changes: () => [...store.getState().unexportedChanges(now())],
  };
}

describe("the changes that no file has", () => {
  it("are none before an edit, also when no file has the subtitles", () => {
    const h = editing();
    expect(h.hasChanges()).toBe(false);
    h.exportAll();
    expect(h.hasChanges()).toBe(false);
  });

  it("are there after a new text and after a deletion, and go with their Undo", () => {
    for (const text of ["ONE", null]) {
      const h = editing();
      h.edit(0, text);
      expect(h.hasChanges()).toBe(true);
      h.undo();
      expect(h.hasChanges()).toBe(false);
      h.redo();
      expect(h.hasChanges()).toBe(true);
    }
  });

  it("go when the user types the text of the recognition again", () => {
    const h = editing();
    h.edit(1, "TWO");
    h.edit(1, "two");
    expect(h.now()).not.toBe(h.first);
    expect(h.hasChanges()).toBe(false);
  });

  it("are the state of each such subtitle, by its start", () => {
    const h = editing();
    h.edit(0, null);
    h.edit(2, "THREE");
    expect(h.changes()).toEqual([
      [0, null],
      [5000, "THREE"],
    ]);
    h.exportEdited(0);
    expect(h.changes()).toEqual([[5000, "THREE"]]);
  });

  it("find the cue also after a deletion before it", () => {
    const h = editing();
    h.edit(0, null);
    h.exportAll();
    expect(h.hasChanges()).toBe(false);
    h.edit(2, "THREE");
    expect(h.hasChanges()).toBe(true);
    h.edit(2, "three");
    expect(h.hasChanges()).toBe(false);
  });

  it("go after an export of Original video, and come with the next edit only", () => {
    const h = editing();
    h.edit(0, "ONE");
    h.edit(1, null);
    h.exportAll();
    expect(h.hasChanges()).toBe(false);
    h.edit(2, "THREE");
    expect(h.hasChanges()).toBe(true);
    h.undo();
    expect(h.hasChanges()).toBe(false);
  });

  it("stay for a subtitle that an export of Edited video does not cover", () => {
    const h = editing();
    h.edit(0, "ONE");
    h.edit(2, "THREE");
    h.exportEdited(0, 1);
    expect(h.hasChanges()).toBe(true);
    h.undo();
    expect(h.hasChanges()).toBe(false);
    h.redo();
    h.exportEdited(2);
    // The two files together have the two changes.
    expect(h.hasChanges()).toBe(false);
  });

  it("are gone for a deletion inside the export of Edited video, and not outside", () => {
    const h = editing();
    h.edit(1, null);
    h.exportEdited(0);
    expect(h.hasChanges()).toBe(true);
    h.exportEdited(0, 1);
    expect(h.hasChanges()).toBe(false);
  });

  it("follow the last export of the subtitle, also after an Undo to an earlier file", () => {
    const h = editing();
    h.edit(0, "ONE");
    h.exportAll();
    h.edit(0, "Uno");
    h.exportAll();
    expect(h.hasChanges()).toBe(false);
    // The last file has `Uno`, and only an older one has `ONE`.
    h.undo();
    expect(h.hasChanges()).toBe(true);
    // The text of the recognition is no change, whatever the file has.
    h.undo();
    expect(h.hasChanges()).toBe(false);
    h.redo();
    h.redo();
    expect(h.hasChanges()).toBe(false);
  });

  it("do not come when an export ends after an Undo or a Redo to a state that a file has", () => {
    const undone = editing();
    undone.edit(0, "ONE");
    undone.exportAll();
    undone.edit(0, "Uno");
    const endAfterUndo = undone.startExport();
    undone.undo();
    expect(undone.hasChanges()).toBe(false);
    endAfterUndo();
    expect(undone.hasChanges()).toBe(false);

    const redone = editing();
    redone.edit(0, null);
    redone.exportAll();
    redone.undo();
    const endAfterRedo = redone.startExport();
    redone.redo();
    expect(redone.hasChanges()).toBe(false);
    endAfterRedo();
    expect(redone.hasChanges()).toBe(false);
  });

  it("follow the last export again after an export of the text that the subtitle has", () => {
    const h = editing();
    h.edit(0, "ONE");
    h.exportAll();
    h.edit(0, "Uno");
    const end = h.startExport();
    h.undo();
    end();
    // The last file has `Uno`, and `ONE` counts because the subtitle had it at the end of the export.
    h.redo();
    expect(h.hasChanges()).toBe(false);
    h.undo();
    expect(h.hasChanges()).toBe(false);
    h.redo();
    h.exportAll();
    h.undo();
    expect(h.hasChanges()).toBe(true);
  });

  it("stay when an export ends that made its cues before the change", () => {
    const h = editing();
    h.edit(0, "ONE");
    const end = h.startExport();
    h.edit(0, "Uno");
    h.edit(1, null);
    end();
    expect(h.changes()).toEqual([
      [0, "Uno"],
      [1000, null],
    ]);
  });

  it("do not follow an export of the subtitles before a new recognition", () => {
    const h = editing();
    h.edit(0, "ONE");
    const end = h.startExport();
    h.store.getState().keep(resultOf(), 0);
    h.edit(0, "ONE");
    end();
    expect(h.changes()).toEqual([[0, "ONE"]]);
  });

  it("are none when no cue is left, and come back with the Undo of the last deletion", () => {
    const h = editing();
    h.edit(0, "ONE");
    h.edit(0, null);
    h.edit(1, null);
    expect(h.hasChanges()).toBe(true);
    h.edit(2, null);
    expect(h.now().cues).toEqual([]);
    expect(h.hasChanges()).toBe(false);
    h.undo();
    expect(h.hasChanges()).toBe(true);
  });

  it("start again with a new recognition and a new import of the same subtitles", () => {
    const h = editing();
    h.edit(0, "ONE");
    h.exportAll();
    h.store.getState().keep(resultOf(), 0);
    expect(h.hasChanges()).toBe(false);
    // The file has `ONE` for the subtitles before, and not for these ones.
    h.edit(0, "ONE");
    expect(h.hasChanges()).toBe(true);
  });

  it("are the same after Clear Timeline and its Undo", () => {
    const h = editing();
    h.edit(0, "ONE");
    h.exportAll();
    h.edit(1, "TWO");
    h.timeline.getState().clearTimeline();
    h.undo();
    expect(h.hasChanges()).toBe(true);
    h.undo();
    expect(h.now().cues[0].text).toBe("ONE");
    expect(h.hasChanges()).toBe(false);
  });

  it("tell the subscribers of the store after an export", () => {
    const h = editing();
    h.edit(0, "ONE");
    const { results } = h.store.getState();
    const answers: boolean[] = [];
    const listener = vi.fn(() => {
      answers.push(h.hasChanges());
    });
    h.store.subscribe(listener);
    h.exportAll();
    expect(answers).toEqual([false]);
    // The list of the subtitle window follows the results, which are the same.
    expect(h.store.getState().results).toBe(results);
  });
});

describe("the videos that count", () => {
  const mediaOf = (path: string, size: number): RecognizedMedia => ({
    path,
    size,
    mtime: 1,
    probe: {
      formatNames: ["mov"],
      audio: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
    },
  });
  const A = mediaOf("/a.mp4", 1);
  const B = mediaOf("/b.mp4", 1);
  const SECOND_TRACK = { index: 2, codec: "aac", sampleRate: 48000, channels: 2 };
  const ofA = resultOf(recognizedAudioKey(A, undefined));
  const ofTrackOfA = resultOf(recognizedAudioKey(A, SECOND_TRACK));
  const ofB = resultOf(recognizedAudioKey(B, undefined));

  const CHANGES: SubtitleChanges = new Map([[0, "ONE"]]);
  const NO_CHANGES: SubtitleChanges = new Map();
  /** `videos` videos, whose `results` have the changes `CHANGES`. */
  const counted = (
    videos: number,
    ...results: SpeechRecognitionResult[]
  ): UnexportedSubtitles => ({
    videos,
    changes: new Map(results.map((result) => [result, CHANGES])),
  });

  /** The count for the clips of `sourceIds`, when each result of `changed` has changes. */
  const countOf = (
    sourceIds: readonly string[],
    changed: readonly SpeechRecognitionResult[],
    sources: Readonly<Record<string, RecognizedMedia>> = { A, B, A2: A },
  ) =>
    unexportedSubtitlesOf({
      clips: sourceIds.map((sourceId) => ({ sourceId })),
      sources,
      results: new Map(
        [ofA, ofTrackOfA, ofB].map((result) => [result.audioKey, result]),
      ),
      changesOf: (result) => (changed.includes(result) ? CHANGES : NO_CHANGES),
    });

  it("are those with a result that has changes", () => {
    expect(countOf(["A", "B"], [])).toEqual(NO_UNEXPORTED_SUBTITLES);
    expect(countOf(["A", "B"], [ofB])).toEqual(counted(1, ofB));
    expect(countOf(["A", "B"], [ofA, ofB])).toEqual(counted(2, ofA, ofB));
  });

  it("count once for two clips, two sources of one file, and two audio tracks", () => {
    expect(countOf(["A", "A", "A2"], [ofA, ofTrackOfA])).toEqual(
      counted(1, ofA, ofTrackOfA),
    );
    // The track that the user does not use now counts too.
    expect(countOf(["A"], [ofTrackOfA])).toEqual(counted(1, ofTrackOfA));
  });

  it("do not count when they are not on the timeline", () => {
    expect(countOf(["B"], [ofA])).toEqual(NO_UNEXPORTED_SUBTITLES);
    expect(countOf([], [ofA, ofB])).toEqual(NO_UNEXPORTED_SUBTITLES);
    // A clip whose source the page does not hold, and another revision of the file.
    expect(countOf(["A"], [ofA], {})).toEqual(NO_UNEXPORTED_SUBTITLES);
    expect(countOf(["A"], [ofA], { A: mediaOf("/a.mp4", 12) })).toEqual(
      NO_UNEXPORTED_SUBTITLES,
    );
  });

  it("have keys that no key of another file or revision starts with", () => {
    for (const other of [
      mediaOf("/a.mp4", 12),
      mediaOf("/a.mp", 1),
      { ...A, mtime: 12 },
    ]) {
      expect(
        recognizedAudioKey(other, undefined).startsWith(recognizedFileKey(A)),
      ).toBe(false);
    }
    // A video with no audio stream has a key too.
    const silent = { ...A, probe: { ...A.probe, audio: null } };
    expect(recognizedAudioKey(silent, undefined).startsWith(recognizedFileKey(A))).toBe(
      true,
    );
  });
});

describe("areSubtitlesListed", () => {
  const a = resultOf("a");
  const b = resultOf("b");
  /** The changes of one video for each first result, each with its state by start. */
  const subtitlesOf = (
    ...videos: [SpeechRecognitionResult, [number, SubtitleState][]][]
  ): UnexportedSubtitles => ({
    videos: videos.length,
    changes: new Map(
      videos.map(([first, changes]) => [first, new Map(changes)] as const),
    ),
  });

  it("needs each change in the prompt, and not only a number that is not larger", () => {
    const both = subtitlesOf([a, [[0, "ONE"]]], [b, [[0, null]]]);
    expect(areSubtitlesListed(NO_UNEXPORTED_SUBTITLES, NO_UNEXPORTED_SUBTITLES)).toBe(
      true,
    );
    expect(areSubtitlesListed(both, both)).toBe(true);
    expect(areSubtitlesListed(subtitlesOf([b, [[0, null]]]), both)).toBe(true);
    expect(areSubtitlesListed(both, subtitlesOf([b, [[0, null]]]))).toBe(false);
    // The same subtitle with another state, another subtitle, and a new recognition.
    for (const other of [
      subtitlesOf([a, [[0, "Uno"]]]),
      subtitlesOf([a, [[0, null]]]),
      subtitlesOf([a, [[1000, "ONE"]]]),
      subtitlesOf([{ ...a }, [[0, "ONE"]]]),
    ]) {
      expect(areSubtitlesListed(other, both)).toBe(false);
    }
  });

  it("covers what is left after an Undo of one of two changes of a video", () => {
    const two = subtitlesOf([
      a,
      [
        [0, "ONE"],
        [1000, null],
      ],
    ]);
    const one = subtitlesOf([a, [[0, "ONE"]]]);
    expect(areSubtitlesListed(one, two)).toBe(true);
    expect(areSubtitlesListed(two, one)).toBe(false);
  });
});
