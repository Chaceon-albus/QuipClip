/** The value of `read_transcript`: a page of the subtitles that a clip has now, or a search in them. */

import type { RecognitionCue } from "@/features/speech/recognition/types";
import { resultOfSource } from "@/features/speech/result/result";
import { boundedText, nextOffsetOf, pageOf } from "./bounds";
import { clipAudioOf, type McpProjectStores } from "./stores";
import {
  MCP_MAX_CUE_TEXT,
  type McpCue,
  type McpList,
  type McpPageRequest,
  type McpProjectVersion,
  type McpReadResult,
  type McpTranscript,
  type ReadTranscriptRequest,
} from "./types";

/** The form of a text in which the search compares: with no case, and one form of each width. */
const searchForm = (text: string): string => text.normalize("NFKC").toLowerCase();

const cueOf = (cue: RecognitionCue, index: number): McpCue => ({
  index,
  startMs: cue.startMs,
  endMs: cue.endMs,
  text: boundedText(cue.text, MCP_MAX_CUE_TEXT),
  truncated: cue.text.length > MCP_MAX_CUE_TEXT,
});

/**
 * The page of the cues whose text has `query`. A long video has many cues, so one pass counts all that
 * match and keeps only those of the page.
 */
function findCues(
  all: readonly RecognitionCue[],
  query: string,
  { offset, limit }: McpPageRequest,
): McpList<McpCue> {
  const wanted = searchForm(query);
  const items: McpCue[] = [];
  let total = 0;
  all.forEach((cue, index) => {
    if (!searchForm(cue.text).includes(wanted)) {
      return;
    }
    if (total >= offset && items.length < limit) {
      items.push(cueOf(cue, index));
    }
    total += 1;
  });
  return { total, items };
}

/**
 * Reads the cues of the effective audio of one clip (ADR 070). The key of a result has the audio stream,
 * so the subtitles of another stream of the file are not found. The source of a clip is the whole file,
 * so each clip of one file has the same cues (ADR 091).
 */
export function readTranscript(
  stores: McpProjectStores,
  version: McpProjectVersion,
  request: ReadTranscriptRequest,
): McpReadResult<McpTranscript> {
  const audio = clipAudioOf(stores, request.clipId);
  if (audio === null) {
    return { ok: false, error: "clipNotFound" };
  }
  const result = resultOfSource(
    stores.results.getState().results,
    audio.media,
    audio.override,
  );
  if (result === null) {
    return { ok: false, error: "transcriptUnavailable" };
  }
  const cues =
    request.query === null
      ? pageOf(result.cues, request, cueOf)
      : findCues(result.cues, request.query, request);
  return {
    ok: true,
    value: {
      ...version,
      clipId: request.clipId,
      audioStreamIndex: audio.stream?.index ?? null,
      cueCount: result.cues.length,
      offset: request.offset,
      nextOffset: nextOffsetOf(cues.total, request),
      cues,
    },
  };
}
