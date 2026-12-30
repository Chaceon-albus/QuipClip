/**
 * The side of the main window of the requests of the subtitle window (ADR 094, "The requests to the
 * main window"; ADR 095, "The change in the main window"; ADR 111, "The request `recognize`"): it takes
 * each request, does its work, and answers.
 *
 * The rules:
 *
 * - Each request that the page took gets an answer, also when the work throws and when the request
 *   has another shape. The subtitle window waits for that answer with no limit of time, but for the one to
 *   `recognize`. A take that failed gets an answer too, because Rust can have counted it.
 * - When the call of an answer fails, one more answer goes, and not a third one. For each request but an
 *   export it is the same answer, because the change can be complete. The answer to an export can be
 *   large, so the second one is a short failure.
 * - A dialog, a menu or a file dialog of the main window does not stop an export or an import, as it
 *   stops a jump. It stops an edit and the open of the Recognize Speech dialog, whose answer is then
 *   `busy` (`takesEdit`). When that dialog itself is open for the same file with nothing over it, the
 *   main window only comes forward.
 * - A recognition that runs stops an import and an edit of the subtitles of the same audio, with the
 *   answer `recognitionRuns` (ADR 110).
 * - Two requests have no order. Each one reads the stores at its own time.
 *
 * An export makes its cues with the functions of Save Subtitles (`saveSubtitlesModel.ts`). For Edited
 * video it waits for the settings first, and then reads all facts in one task, so they belong
 * together. The read of the starts of the pieces comes after that, and a later change of a store does
 * not change the cues.
 *
 * Each export gets a number in the order of the starts, and the answer with its cues has it. The server
 * keeps the subtitles of one export (`ExportedSubtitles`), the last one that started. The request
 * `exported` with its number says that the file is written (ADR 095, "The changes that no file has").
 * Another number changes nothing. Two exports run at the same time only when the user closed the window
 * during the first one and opened it again. No window gets the answer to the first one then, so it does
 * not take the place of the second one.
 *
 * An import and an edit run in one task from the first check to the store of the result, and the open of
 * the Recognize Speech dialog runs in one task too. So nothing changes between their checks and their
 * work. `handlers` has the work of each kind of request.
 *
 * All effects are injected, so the tests need no store and no Tauri shell.
 */

import type { AudioStreamOverride } from "@/features/media/audioStream";
import type { PieceStartsResult } from "@/features/speech/pieceStarts/client";
import type { PieceStartsRequest } from "@/features/speech/pieceStarts/types";
import { editSubtitle } from "@/features/speech/result/edit";
import { numberOfResult, numberOfSubtitles } from "@/features/speech/result/number";
import { recognizedAudioKey, resultOfSource } from "@/features/speech/result/result";
import type { RecognitionResultStore } from "@/features/speech/result/store";
import type { ExportedSubtitles } from "@/features/speech/result/unexported";
import type {
  AnswerSubtitlesRequestResult,
  SubtitleEditAnswer,
  SubtitleEditRequest,
  SubtitleExportAnswer,
  SubtitleExportRequest,
  SubtitleImportAnswer,
  SubtitleImportRequest,
  SubtitleRecognizeAnswer,
  SubtitleRecognizeBlock,
  SubtitleRecognizeRequest,
  SubtitlesAnswer,
  SubtitlesAnswers,
  SubtitlesExportedAnswer,
  SubtitlesExportedRequest,
  SubtitlesRequest,
  SubtitlesRequestFailed,
  TakeSubtitlesRequestResult,
} from "@/features/speech/subtitlesWindow";
import { errorText } from "@/lib/errorText";
import { importedSubtitlesOf, type SubtitledMedia } from "./importSubtitlesModel";
import type {
  RecognizeSpeechDialog,
  RecognizeSpeechOutcome,
  RecognizeSpeechTarget,
} from "./recognizeSpeechDialogController";
import {
  editedVideoRequest,
  exportedOriginalVideo,
  originalVideoSubtitles,
  selectedVideoOf,
  type SaveSubtitlesOffer,
} from "./saveSubtitlesModel";

/** A video of the timeline, with the choice of its audio track. */
export interface TimelineVideo {
  readonly media: SubtitledMedia;
  readonly override: AudioStreamOverride | undefined;
}

/** A file of the timeline that the Recognize Speech dialog can open for. */
export interface RecognizableVideo {
  readonly target: RecognizeSpeechTarget;
  /** True when the file has an audio track that a recognition can read. */
  readonly hasAudio: boolean;
}

/** True when the recognition gave subtitles, which the subtitle window lists. */
function gaveSubtitles(outcome: RecognizeSpeechOutcome): boolean {
  return outcome.kind === "finished" && outcome.cueCount > 0;
}

/** What `createSubtitlesWindowRequests` reads and calls. */
export interface SubtitlesWindowRequestsDependencies {
  /** Takes a request (`takeSubtitlesRequest`). */
  readonly take: (number: number) => Promise<TakeSubtitlesRequestResult>;
  /** Answers a request (`answerSubtitlesRequest`). */
  readonly answer: (
    number: number,
    answer: SubtitlesAnswer,
  ) => Promise<AnswerSubtitlesRequestResult>;
  /**
   * Reads the settings when the page has none, and resolves at the end of that read, also when it
   * fails (`loadSettingsWhenMissing`).
   */
  readonly loadSettings: () => Promise<void>;
  /** What Save Subtitles can save now. */
  readonly readOffer: () => SaveSubtitlesOffer;
  /** The suggested name of the file of the edited video now. */
  readonly readEditedVideoName: () => string | null;
  /** Asks `export_piece_starts` for the starts (`readPieceStarts`). */
  readonly readStarts: (request: PieceStartsRequest) => Promise<PieceStartsResult>;
  /** The video of a source now, or null when no clip on the timeline has the source. */
  readonly readVideo: (sourceId: string) => TimelineVideo | null;
  /** The video of a clip now, or null when the timeline does not have the clip. */
  readonly readClipVideo: (clipId: string) => TimelineVideo | null;
  /**
   * True while the page takes an edit (ADR 095, "When the main window takes an edit"). Undo of an
   * edit must work at each such time. The Recognize Speech dialog opens at the same times (ADR 111).
   */
  readonly takesEdit: () => boolean;
  /**
   * Sends the list with each change until now to the window. Gives a revision: each list with that revision,
   * or with a higher one, was made after these changes. The number says nothing when the window closed
   * (`SubtitlesWindowSender.sendNow`).
   */
  readonly sendList: () => number;
  /** The key of the audio that a recognition reads now, or null (`recognizedAudioNow`). */
  readonly readRecognizedAudio: () => string | null;
  /**
   * True while nothing is over the open Recognize Speech dialog: no other dialog, no menu and no file
   * dialog, and no quit that runs.
   */
  readonly isRecognizeSpeechOnTop: () => boolean;
  /** The Recognize Speech dialog of the page. */
  readonly recognizeSpeech: Pick<RecognizeSpeechDialog, "store" | "open" | "show">;
  /** The file of a source now, or null when no clip on the timeline has the source. */
  readonly readRecognizable: (sourceId: string) => RecognizableVideo | null;
  /** Brings the main window forward, and gives it the focus. */
  readonly bringForward: () => void;
  /** The results of the page. */
  readonly results: RecognitionResultStore;
}

export interface SubtitlesWindowRequests {
  /**
   * Serves the request with the number `number`. The promise resolves after the last call of the
   * answer, and it never rejects.
   */
  readonly serve: (number: number) => Promise<void>;
}

type Kind = SubtitlesRequest["kind"];

/** How the main window serves the requests of the kind `K`. */
interface Handler<K extends Kind> {
  /** Does the work, and gives the answer. */
  readonly answer: (
    request: Extract<SubtitlesRequest, { readonly kind: K }>,
  ) => SubtitlesAnswers[K] | Promise<SubtitlesAnswers[K]>;
  /**
   * What goes after the call of the answer failed: the `same` answer again, or the `short` failure in
   * place of an answer that can be large.
   */
  readonly secondAnswer: "same" | "short";
}

type Handlers = { readonly [K in Kind]: Handler<K> };

/** The answer for work that failed with no reason of its own. `detail` is the diagnostic. */
function failedWith(detail: string | null): SubtitlesRequestFailed {
  return { kind: "failed", detail };
}

/** Creates the server of the requests of one page. */
export function createSubtitlesWindowRequests({
  take,
  answer: sendAnswer,
  loadSettings,
  readOffer,
  readEditedVideoName,
  readStarts,
  readVideo,
  readClipVideo,
  takesEdit,
  sendList,
  readRecognizedAudio,
  isRecognizeSpeechOnTop,
  recognizeSpeech,
  readRecognizable,
  bringForward,
  results,
}: SubtitlesWindowRequestsDependencies): SubtitlesWindowRequests {
  /** The number of the export that started last. */
  let exports = 0;
  /** The subtitles of that export, from its answer to its report, or null. */
  let lastExport: readonly ExportedSubtitles[] | null = null;

  /** Keeps the subtitles of the export `number`, unless an export started after it. */
  const keepExport = (number: number, exported: readonly ExportedSubtitles[]): void => {
    if (number === exports) {
      lastExport = exported;
    }
  };

  const exportEditedVideo = async (number: number): Promise<SubtitleExportAnswer> => {
    await loadSettings();
    // One task from here to the call of `readStarts`, so the facts are from one moment.
    const { editedVideo } = readOffer();
    const name = readEditedVideoName();
    if (editedVideo.kind === "blocked") {
      return { kind: "refused", form: "editedVideo", reason: editedVideo.reason };
    }
    const starts = await readStarts(editedVideo.scope);
    if (starts.kind === "failed") {
      return { kind: "startsFailed", form: "editedVideo", failure: starts.failure };
    }
    const { cues, suggestedName } = editedVideoRequest(
      editedVideo.parts,
      starts.starts,
      name,
    );
    keepExport(number, editedVideo.exported);
    return {
      kind: "ready",
      form: "editedVideo",
      number,
      cues,
      suggestedName,
      videosWithoutSubtitles: editedVideo.videosWithoutSubtitles,
    };
  };

  const exportSubtitles = (
    request: SubtitleExportRequest,
  ): SubtitleExportAnswer | Promise<SubtitleExportAnswer> => {
    exports += 1;
    lastExport = null;
    const number = exports;
    switch (request.form) {
      case "editedVideo":
        return exportEditedVideo(number);
      case "originalVideo": {
        const { form, sourceId, format } = request;
        const video = selectedVideoOf(readOffer().videos, sourceId);
        if (video === null) {
          return {
            kind: "refused",
            form,
            reason: readVideo(sourceId) === null ? "notOnTimeline" : "noSubtitles",
          };
        }
        keepExport(number, exportedOriginalVideo(video));
        return {
          kind: "ready",
          form,
          number,
          ...originalVideoSubtitles(video, format),
        };
      }
    }
  };

  const noteExported = ({
    number,
  }: SubtitlesExportedRequest): SubtitlesExportedAnswer => {
    if (lastExport === null || number !== exports) {
      return { kind: "unknownExport" };
    }
    results.getState().noteExport(lastExport);
    lastExport = null;
    return { kind: "noted" };
  };

  const importSubtitles = ({
    sourceId,
    cues,
    replaces,
  }: SubtitleImportRequest): SubtitleImportAnswer => {
    const video = readVideo(sourceId);
    if (video === null) {
      return { kind: "refused", reason: "notOnTimeline" };
    }
    const audioKey = recognizedAudioKey(video.media, video.override);
    if (readRecognizedAudio() === audioKey) {
      return { kind: "refused", reason: "recognitionRuns" };
    }
    const imported = importedSubtitlesOf(cues, video.media, video.override);
    if (imported.kind === "refused") {
      return imported;
    }
    const { results: stored, removals, keep, unexportedChanges } = results.getState();
    const before = stored.get(audioKey);
    // A recognition that found no speech gives a result with no cue, and so does the deletion of the
    // last cue. An import replaces neither with a question.
    if (before !== undefined && before.cues.length > 0) {
      const result = numberOfResult(before);
      const hasChanges = unexportedChanges(before).size > 0;
      // An Undo, an export and a Redo after the question give the same result with changes that the
      // question did not name.
      if (replaces?.result !== result || (hasChanges && !replaces.hasChanges)) {
        return { kind: "hasSubtitles", count: before.cues.length, result, hasChanges };
      }
    }
    // No removal can come between the read of `removals` and this call, so the store keeps it.
    keep(imported.result, removals);
    return {
      kind: "imported",
      count: imported.result.cues.length,
      leftOut: imported.leftOut,
    };
  };

  const changeSubtitle = ({
    clipId,
    subtitles,
    startMs,
    endMs,
    text,
  }: SubtitleEditRequest): SubtitleEditAnswer => {
    if (!takesEdit()) {
      return { kind: "busy" };
    }
    const video = readClipVideo(clipId);
    const before =
      video === null
        ? null
        : resultOfSource(results.getState().results, video.media, video.override);
    if (before === null || numberOfSubtitles(before) !== subtitles) {
      return { kind: "gone" };
    }
    const edit = editSubtitle(before, { startMs, endMs }, text);
    switch (edit.kind) {
      case "unchanged":
        // The subtitles have that text, and no step goes into the history.
        return { kind: "edited", revision: sendList() };
      case "edited":
        // The end of the recognition would replace the subtitles, and the change with them (ADR 110).
        if (readRecognizedAudio() === before.audioKey) {
          return { kind: "recognitionRuns" };
        }
        return results.getState().edit(before, edit.result)
          ? { kind: "edited", revision: sendList() }
          : { kind: "gone" };
      case "gone":
      case "tooLong":
        return { kind: edit.kind };
    }
  };

  /**
   * Opens the Recognize Speech dialog for the source, or on the recognition that runs. Gives the reason
   * when it does not, or null when the dialog is open.
   */
  const openRecognition = (sourceId: string | null): SubtitleRecognizeBlock | null => {
    const { open, phase, target } = recognizeSpeech.store.getState();
    const isRunning = phase.kind === "running" || phase.kind === "canceling";
    if (open) {
      if (!isRecognizeSpeechOnTop()) {
        return "busy";
      }
      if (sourceId === null && phase.kind === "idle") {
        return "notRunning";
      }
      return isRunning || sourceId === null || sourceId === target?.sourceId
        ? null
        : "busy";
    }
    if (!takesEdit()) {
      return "busy";
    }
    if (isRunning || (sourceId === null && phase.kind === "ended")) {
      recognizeSpeech.show();
      return null;
    }
    if (sourceId === null) {
      return "notRunning";
    }
    const video = readRecognizable(sourceId);
    if (video === null) {
      return "notOnTimeline";
    }
    if (!video.hasAudio) {
      return "noAudio";
    }
    if (phase.kind === "ended" && !gaveSubtitles(phase.outcome)) {
      // A new setup would drop the outcome, and the subtitle window does not say why it has no subtitles.
      recognizeSpeech.show();
      return null;
    }
    recognizeSpeech.open(video.target);
    return null;
  };

  const recognize = ({
    sourceId,
  }: SubtitleRecognizeRequest): SubtitleRecognizeAnswer => {
    const reason = openRecognition(sourceId);
    if (reason !== null) {
      return { kind: "refused", reason };
    }
    bringForward();
    return { kind: "opened" };
  };

  /** The work of each kind of request. */
  const handlers: Handlers = {
    export: { answer: exportSubtitles, secondAnswer: "short" },
    exported: { answer: noteExported, secondAnswer: "same" },
    import: { answer: importSubtitles, secondAnswer: "same" },
    edit: { answer: changeSubtitle, secondAnswer: "same" },
    recognize: { answer: recognize, secondAnswer: "same" },
  };

  const answerTo = async (request: SubtitlesRequest): Promise<SubtitlesAnswer> => {
    // The handler of the kind of `request` takes that request. TypeScript does not know that the two
    // belong together.
    const { answer } = handlers[request.kind] as {
      readonly answer: (
        request: SubtitlesRequest,
      ) => SubtitlesAnswer | Promise<SubtitlesAnswer>;
    };
    try {
      return await answer(request);
    } catch (error) {
      console.error("Failed to serve a request of the subtitle window:", error);
      return failedWith(errorText(error));
    }
  };

  /** Sends one answer. Gives the diagnostic of a call that failed, or null after an answer. */
  const send = async (
    number: number,
    answer: SubtitlesAnswer,
  ): Promise<{ readonly detail: string | null } | null> => {
    try {
      const result = await sendAnswer(number, answer);
      if (result.kind !== "failed") {
        // `notWaiting` is no failure: the request ended before the answer.
        return null;
      }
      console.error("Failed to answer the subtitle window:", result.failure);
      return { detail: result.failure.detail };
    } catch (error) {
      console.error("Failed to answer the subtitle window:", error);
      return { detail: errorText(error) };
    }
  };

  const takeRequest = async (number: number): Promise<TakeSubtitlesRequestResult> => {
    try {
      return await take(number);
    } catch (error) {
      return { kind: "failed", failure: { code: "unknown", detail: errorText(error) } };
    }
  };

  return {
    serve: async (number) => {
      const taken = await takeRequest(number);
      switch (taken.kind) {
        case "none":
          return;
        case "unreadable":
        case "failed": {
          const answer = failedWith(
            taken.kind === "failed" ? taken.failure.detail : null,
          );
          if ((await send(number, answer)) !== null) {
            await send(number, answer);
          }
          return;
        }
        case "request": {
          const { request } = taken;
          const answer = await answerTo(request);
          const failure = await send(number, answer);
          if (failure !== null) {
            await send(
              number,
              handlers[request.kind].secondAnswer === "same"
                ? answer
                : failedWith(failure.detail),
            );
          }
          return;
        }
      }
    },
  };
}
