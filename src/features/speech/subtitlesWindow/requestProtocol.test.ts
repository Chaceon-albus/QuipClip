import { describe, expect, it } from "vitest";
import { EDITED_VIDEO_BLOCKS } from "../editedVideo/types";
import { PIECE_STARTS_FAILURE_CODES } from "../pieceStarts/types";
import {
  parseSubtitlesAnswer,
  parseSubtitlesRequest,
  parseSubtitlesRequestNumber,
} from "./requestProtocol";
import {
  ORIGINAL_VIDEO_BLOCKS,
  SUBTITLE_EDIT_BLOCKS,
  SUBTITLE_IMPORT_BLOCKS,
  SUBTITLE_RECOGNIZE_BLOCKS,
  type SubtitleEditAnswer,
  type SubtitleEditRequest,
  type SubtitleExportAnswer,
  type SubtitleExportRequest,
  type SubtitleImportAnswer,
  type SubtitleImportRequest,
  type SubtitleRecognizeAnswer,
  type SubtitleRecognizeRequest,
  type SubtitlesExportedAnswer,
  type SubtitlesExportedRequest,
  type SubtitlesRequest,
  type SubtitlesRequestFailed,
} from "./requests";

const CUES = [
  { startMs: 0, endMs: 900, text: "one\ntwo" },
  { startMs: 900, endMs: 1500, text: "你好" },
];

const EDITED: SubtitleExportRequest = { kind: "export", form: "editedVideo" };
const ORIGINAL: SubtitleExportRequest = {
  kind: "export",
  form: "originalVideo",
  sourceId: "source-1",
  format: "json",
};
const EXPORTED: SubtitlesExportedRequest = { kind: "exported", number: 4 };
const IMPORT: SubtitleImportRequest = {
  kind: "import",
  sourceId: "source-1",
  cues: CUES,
  replaces: null,
};

const EDIT: SubtitleEditRequest = {
  kind: "edit",
  clipId: "clip-1",
  subtitles: 3,
  startMs: 0,
  endMs: 900,
  text: "one\ntwo",
};
const RECOGNIZE: SubtitleRecognizeRequest = { kind: "recognize", sourceId: "source-1" };

const READY_EDITED = {
  kind: "ready",
  form: "editedVideo",
  number: 4,
  cues: CUES,
  suggestedName: "talk.srt",
  videosWithoutSubtitles: 2,
} as const satisfies SubtitleExportAnswer;
const READY_ORIGINAL = {
  kind: "ready",
  form: "originalVideo",
  number: 5,
  cues: CUES,
  suggestedName: null,
  video: "a.flv",
  engine: "funAsrNano",
  language: "zh",
} as const satisfies SubtitleExportAnswer;

/** `value` after its way through the JSON of the two commands. */
const sent = (value: unknown): unknown => JSON.parse(JSON.stringify(value));

describe("parseSubtitlesRequestNumber", () => {
  it("takes the number of a request, and no other payload", () => {
    expect(parseSubtitlesRequestNumber({ number: 7 })).toBe(7);
    for (const value of [
      null,
      7,
      [7],
      {},
      { number: 1.5 },
      { number: -1 },
      { number: "7" },
    ]) {
      expect(parseSubtitlesRequestNumber(value), JSON.stringify(value)).toBeNull();
    }
  });
});

describe("parseSubtitlesRequest (ADR 094)", () => {
  it("reads each request back as it was sent", () => {
    const requests: SubtitlesRequest[] = [
      EDITED,
      ORIGINAL,
      { ...ORIGINAL, format: "srt" },
      EXPORTED,
      IMPORT,
      { ...IMPORT, replaces: { result: 3, hasChanges: true } },
      EDIT,
      { ...EDIT, text: "" },
      { ...EDIT, text: null },
      RECOGNIZE,
      { ...RECOGNIZE, sourceId: null },
    ];
    for (const request of requests) {
      expect(parseSubtitlesRequest(sent(request))).toStrictEqual(request);
    }
  });

  it("refuses each other shape", () => {
    for (const value of [
      null,
      undefined,
      "export",
      [],
      {},
      { kind: "exported" },
      { ...EXPORTED, number: null },
      { ...EXPORTED, number: "4" },
      { ...EXPORTED, number: -1 },
      // The name of a member of each object is not a kind.
      { kind: "toString" },
      { kind: ["export"], form: "editedVideo" },
      { kind: "export" },
      { kind: "export", form: "other" },
      { ...ORIGINAL, sourceId: undefined },
      { ...ORIGINAL, format: "vtt" },
      { ...ORIGINAL, format: undefined },
      { ...IMPORT, sourceId: 1 },
      { ...IMPORT, replaces: undefined },
      { ...IMPORT, replaces: 3 },
      { ...IMPORT, replaces: { result: -1, hasChanges: true } },
      { ...IMPORT, replaces: { result: 3 } },
      { ...IMPORT, replaces: { result: 3, hasChanges: 1 } },
      { ...IMPORT, cues: [] },
      { ...IMPORT, cues: [{ startMs: 1, endMs: 1, text: "a" }] },
      { ...IMPORT, cues: [CUES[1], CUES[0]] },
      { kind: "edit" },
      { ...EDIT, clipId: null },
      { ...EDIT, subtitles: undefined },
      { ...EDIT, subtitles: 1.5 },
      { ...EDIT, startMs: -1 },
      { ...EDIT, endMs: "900" },
      // A request with no text must say so with null.
      { ...EDIT, text: undefined },
      { ...EDIT, text: 1 },
      // The request for the recognition that runs must say so with null.
      { kind: "recognize" },
      { ...RECOGNIZE, sourceId: 1 },
    ]) {
      expect(parseSubtitlesRequest(value), JSON.stringify(value)).toBeNull();
    }
  });
});

describe("parseSubtitlesAnswer (ADR 094)", () => {
  const editedAnswers: SubtitleExportAnswer[] = [
    READY_EDITED,
    ...EDITED_VIDEO_BLOCKS.map((reason) => ({
      kind: "refused" as const,
      form: "editedVideo" as const,
      reason,
    })),
    ...PIECE_STARTS_FAILURE_CODES.map((code) => ({
      kind: "startsFailed" as const,
      form: "editedVideo" as const,
      failure: { code, detail: "a fault" },
    })),
  ];
  const originalAnswers: SubtitleExportAnswer[] = [
    READY_ORIGINAL,
    { ...READY_ORIGINAL, engine: null, language: null },
    ...ORIGINAL_VIDEO_BLOCKS.map((reason) => ({
      kind: "refused" as const,
      form: "originalVideo" as const,
      reason,
    })),
  ];
  const importAnswers: SubtitleImportAnswer[] = [
    { kind: "imported", count: 812, leftOut: 0 },
    { kind: "hasSubtitles", count: 5, result: 3, hasChanges: true },
    { kind: "hasSubtitles", count: 5, result: 3, hasChanges: false },
    ...SUBTITLE_IMPORT_BLOCKS.map((reason) => ({ kind: "refused" as const, reason })),
  ];
  const exportedAnswers: SubtitlesExportedAnswer[] = [
    { kind: "noted" },
    { kind: "unknownExport" },
  ];
  const editAnswers: SubtitleEditAnswer[] = [
    { kind: "edited", revision: 0 },
    // The page makes a revision from the time in microseconds.
    { kind: "edited", revision: 1_798_000_000_000_000 },
    ...SUBTITLE_EDIT_BLOCKS.map((kind) => ({ kind })),
  ];
  const recognizeAnswers: SubtitleRecognizeAnswer[] = [
    { kind: "opened" },
    ...SUBTITLE_RECOGNIZE_BLOCKS.map((reason) => ({
      kind: "refused" as const,
      reason,
    })),
  ];

  it("reads each answer back as it was sent", () => {
    for (const [request, answers] of [
      [EDITED, editedAnswers],
      [ORIGINAL, originalAnswers],
      [EXPORTED, exportedAnswers],
      [IMPORT, importAnswers],
      [EDIT, editAnswers],
      [RECOGNIZE, recognizeAnswers],
    ] as const) {
      for (const answer of answers) {
        expect(parseSubtitlesAnswer(request, sent(answer))).toStrictEqual(answer);
      }
    }
  });

  it("reads the short failure as an answer to each request", () => {
    // The main window sends it when the call of a large answer failed.
    for (const detail of ["the answer is too large", null]) {
      const failed: SubtitlesRequestFailed = { kind: "failed", detail };
      for (const request of [EDITED, ORIGINAL, EXPORTED, IMPORT, EDIT, RECOGNIZE]) {
        expect(parseSubtitlesAnswer(request, sent(failed))).toStrictEqual(failed);
      }
    }
  });

  it("refuses an answer to another request", () => {
    for (const [request, answers] of [
      [
        EDITED,
        [...originalAnswers, ...exportedAnswers, ...importAnswers, ...editAnswers],
      ],
      [
        EXPORTED,
        [...editedAnswers, ...originalAnswers, ...importAnswers, ...editAnswers],
      ],
      [ORIGINAL, [...editedAnswers, ...importAnswers, ...editAnswers]],
      [
        IMPORT,
        [...editedAnswers.slice(0, 1), ...originalAnswers.slice(0, 1), ...editAnswers],
      ],
      [
        EDIT,
        [
          ...editedAnswers,
          ...originalAnswers,
          ...exportedAnswers,
          ...importAnswers,
          ...recognizeAnswers,
        ],
      ],
      [
        RECOGNIZE,
        [
          ...editedAnswers,
          ...originalAnswers.slice(0, 1),
          ...exportedAnswers,
          { kind: "imported", count: 812, leftOut: 0 },
          { kind: "refused", reason: "noCueLeft" },
          ...editAnswers,
        ],
      ],
    ] as const) {
      for (const answer of answers) {
        expect(
          parseSubtitlesAnswer(request, sent(answer)),
          JSON.stringify(answer),
        ).toBeNull();
      }
    }
  });

  it("refuses each other shape", () => {
    const cases: [SubtitlesRequest, unknown[]][] = [
      [
        EDITED,
        [
          null,
          "ready",
          [],
          {},
          { kind: "failed" },
          { kind: "failed", detail: 1 },
          { ...READY_EDITED, cues: [] },
          { ...READY_EDITED, cues: null },
          { ...READY_EDITED, suggestedName: undefined },
          { ...READY_EDITED, number: undefined },
          { ...READY_EDITED, videosWithoutSubtitles: -1 },
          { kind: "refused", form: "editedVideo", reason: "notOnTimeline" },
          { kind: "startsFailed", form: "editedVideo" },
          {
            kind: "startsFailed",
            form: "editedVideo",
            failure: { code: "other", detail: null },
          },
          {
            kind: "startsFailed",
            form: "editedVideo",
            failure: { code: "noAudio" },
          },
        ],
      ],
      [
        ORIGINAL,
        [
          { ...READY_ORIGINAL, video: null },
          { ...READY_ORIGINAL, number: undefined },
          { ...READY_ORIGINAL, number: 1.5 },
          { ...READY_ORIGINAL, engine: "other" },
          { ...READY_ORIGINAL, engine: undefined },
          { ...READY_ORIGINAL, language: "fr" },
          { ...READY_ORIGINAL, cues: [CUES[1], CUES[0]] },
          { kind: "refused", form: "originalVideo", reason: "noSegments" },
          { kind: "startsFailed", form: "originalVideo", failure: null },
        ],
      ],
      [
        IMPORT,
        [
          { kind: "imported", count: 1 },
          { kind: "imported", count: 1.5, leftOut: 0 },
          { kind: "hasSubtitles", count: 1, hasChanges: false },
          { kind: "hasSubtitles", result: 1, hasChanges: false },
          { kind: "hasSubtitles", count: 1, result: 1 },
          { kind: "hasSubtitles", count: 1, result: 1, hasChanges: null },
          { kind: "refused", reason: "noSubtitles" },
        ],
      ],
      [
        EDIT,
        [
          { kind: "edited" },
          { kind: "edited", revision: null },
          { kind: "edited", revision: "1" },
          { kind: "edited", revision: -1 },
          { kind: "edited", revision: 1.5 },
          { kind: "changed", revision: 1 },
        ],
      ],
    ];
    for (const [request, values] of cases) {
      for (const value of values) {
        expect(parseSubtitlesAnswer(request, value), JSON.stringify(value)).toBeNull();
      }
    }
  });
});
