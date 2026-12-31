import { describe, expect, it } from "vitest";
import { parseMcpReadRequest, parseResolveMediaRequest } from "./request";

const CLIP = { projectId: "p", revision: 3, clipId: "c" };
const TRANSCRIPT = { tool: "read_transcript", ...CLIP };
const WAVEFORM = { tool: "get_waveform", ...CLIP, startMs: 0, durationMs: 1000 };

describe("parseResolveMediaRequest", () => {
  const MEDIA = { tool: "resolve_media", ...CLIP };

  it("reads the private request, which is none of the reads of a client", () => {
    expect(parseResolveMediaRequest(MEDIA)).toEqual(MEDIA);
    expect(parseMcpReadRequest(MEDIA)).toBeNull();
  });

  it.each([
    ["no object", null],
    ["another tool", { ...MEDIA, tool: "get_project" }],
    ["an unknown field", { ...MEDIA, path: "/a" }],
    [
      "an unknown field in the place of the clip",
      { tool: "resolve_media", projectId: "p", revision: 3, path: "/a" },
    ],
    ["no project", { ...MEDIA, projectId: null }],
    ["an empty clip", { ...MEDIA, clipId: "" }],
    ["a clip that is too long", { ...MEDIA, clipId: "c".repeat(201) }],
    ["no revision", { tool: "resolve_media", projectId: "p", clipId: "c" }],
    ["a revision with a fraction", { ...MEDIA, revision: 1.5 }],
    ["a negative revision", { ...MEDIA, revision: -1 }],
    ["a revision as text", { ...MEDIA, revision: "3" }],
  ])("refuses %s", (_name, request) => {
    expect(parseResolveMediaRequest(request)).toBeNull();
  });
});

describe("parseMcpReadRequest", () => {
  it("fills in the optional fields, also when they are null", () => {
    const project = {
      tool: "get_project",
      offset: 0,
      limit: 50,
      projectId: null,
      revision: null,
    };
    expect(parseMcpReadRequest({ tool: "get_project" })).toEqual(project);
    expect(
      parseMcpReadRequest({
        tool: "get_project",
        offset: null,
        limit: null,
        projectId: null,
        revision: null,
      }),
    ).toEqual(project);
    expect(parseMcpReadRequest(TRANSCRIPT)).toEqual({
      ...TRANSCRIPT,
      offset: 0,
      limit: 50,
      query: null,
    });
    expect(parseMcpReadRequest(WAVEFORM)).toEqual({ ...WAVEFORM, buckets: 100 });
  });

  it("limits the page and the buckets, and trims the query", () => {
    expect(parseMcpReadRequest({ tool: "get_project", limit: 9999 })).toMatchObject({
      limit: 50,
    });
    expect(parseMcpReadRequest({ ...WAVEFORM, buckets: 9999 })).toMatchObject({
      buckets: 200,
    });
    expect(parseMcpReadRequest({ ...TRANSCRIPT, query: "  a b " })).toMatchObject({
      query: "a b",
    });
    expect(parseMcpReadRequest({ ...TRANSCRIPT, query: "   " })).toMatchObject({
      query: null,
    });
  });

  it("counts the code points of a query, not its UTF-16 units", () => {
    // Each emoji is one code point and two UTF-16 units.
    const longest = "😀".repeat(200);
    expect(parseMcpReadRequest({ ...TRANSCRIPT, query: longest })).toMatchObject({
      query: longest,
    });
    for (const query of ["😀".repeat(201), "😀".repeat(100) + "a".repeat(101)]) {
      expect(parseMcpReadRequest({ ...TRANSCRIPT, query })).toBeNull();
    }
  });

  it.each([
    ["no object", null],
    ["a list", [{ tool: "get_project" }]],
    ["no tool", {}],
    ["an unknown tool", { tool: "toString" }],
    ["an unknown field", { tool: "get_project", path: "/a" }],
    ["a negative offset", { tool: "get_project", offset: -1 }],
    ["a limit of 0", { tool: "get_project", limit: 0 }],
    ["a limit as text", { tool: "get_project", limit: "5" }],
    ["a revision with a fraction", { tool: "get_project", revision: 1.5 }],
    ["an empty project", { tool: "get_project", projectId: "" }],
    ["a clip request with no revision", { ...TRANSCRIPT, revision: undefined }],
    ["a clip request with no clip", { ...WAVEFORM, clipId: null }],
    ["a query that is too long", { ...TRANSCRIPT, query: "a".repeat(201) }],
    ["a negative start", { ...WAVEFORM, startMs: -1 }],
    ["no duration", { ...WAVEFORM, durationMs: 0 }],
    ["a time that is not finite", { ...WAVEFORM, startMs: Number.NaN }],
    ["an end that is not exact", { ...WAVEFORM, startMs: Number.MAX_SAFE_INTEGER }],
    ["no buckets", { ...WAVEFORM, buckets: 0 }],
  ])("refuses %s", (_name, request) => {
    expect(parseMcpReadRequest(request)).toBeNull();
  });
});
