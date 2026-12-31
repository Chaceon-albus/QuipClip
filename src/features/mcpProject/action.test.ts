import { describe, expect, it } from "vitest";
import { MCP_MAX_REORDER_SEGMENTS, parseMcpActionRequest } from "./action";

const HEAD = {
  projectId: "open-1",
  revision: 3,
  owner: "0123456789abcdef0123456789abcdef",
  expiresAtMs: 1_800_000_000_000,
};
const START = { clipId: "c1", pts: "-9007199254740993" };
const END = { clipId: "c2", pts: "9007199254740993" };

const parse = (fields: object) => parseMcpActionRequest({ ...HEAD, ...fields });
const control = (fields: object) => parse({ tool: "control_playback", ...fields });
const edit = (fields: object) => parse({ tool: "edit_segment", ...fields });

describe("parseMcpActionRequest", () => {
  it("reads each action of the playback, with its fields only", () => {
    for (const fields of [
      { action: "play" },
      { action: "pause" },
      { action: "stepForward" },
      { action: "stepBackward" },
      { action: "seek", clipId: "c1", atMs: 0 },
      { action: "selectClip", clipId: "c1" },
    ]) {
      expect(control(fields)).toEqual({
        ...HEAD,
        action: { tool: "control_playback", control: fields },
      });
    }
  });

  it("reads each edit, and keeps a PTS that no JavaScript number holds", () => {
    for (const fields of [
      { action: "create", start: START, end: END },
      { action: "create", start: START, end: END, name: "Intro" },
      { action: "update", segmentId: "s1", start: START },
      { action: "update", segmentId: "s1", end: END, name: "Intro" },
      { action: "delete", segmentId: "s1" },
      { action: "reorder", segmentIds: ["s2", "s1"] },
      { action: "undo" },
      { action: "redo" },
    ]) {
      expect(edit(fields)).toEqual({
        ...HEAD,
        action: { tool: "edit_segment", edit: fields },
      });
    }
  });

  it("reads an empty name of an update as the removal of the name", () => {
    expect(edit({ action: "update", segmentId: "s1", name: "" })?.action).toEqual({
      tool: "edit_segment",
      edit: { action: "update", segmentId: "s1", name: null },
    });
  });

  it("reads a selection and the two scopes of an export", () => {
    expect(parse({ tool: "select_segment", segmentId: "s1" })?.action).toEqual({
      tool: "select_segment",
      segmentId: "s1",
    });
    for (const scope of ["all", "selected"]) {
      expect(parse({ tool: "open_export", scope })?.action).toEqual({
        tool: "open_export",
        scope,
      });
    }
  });

  it("takes a null of Rust as a field that is absent", () => {
    expect(control({ action: "play", clipId: null, atMs: null })).not.toBeNull();
    // A null name is no change. Only an empty name removes it.
    expect(edit({ action: "update", segmentId: "s1", name: null })).toBeNull();
    expect(control({ action: "seek", clipId: "c1", atMs: null })).toBeNull();
    // An unknown field is never valid, also with no value.
    expect(control({ action: "play", path: null })).toBeNull();
  });

  it("refuses a request with no valid project, revision, owner or time", () => {
    for (const fields of [
      { projectId: undefined },
      { projectId: "" },
      { projectId: "x".repeat(201) },
      { revision: null },
      { revision: -1 },
      { revision: 1.5 },
      { revision: Number.MAX_SAFE_INTEGER + 1 },
      { revision: "3" },
      { owner: undefined },
      { owner: "" },
      { owner: HEAD.owner.toUpperCase() },
      { owner: `${HEAD.owner}0` },
      { owner: `${HEAD.owner}\n` },
      { expiresAtMs: undefined },
      { expiresAtMs: Number.POSITIVE_INFINITY },
      { expiresAtMs: "1800000000000" },
      { connectionId: "c" },
    ]) {
      expect(control({ action: "play", ...fields }), JSON.stringify(fields)).toBeNull();
    }
  });

  it("refuses an unknown tool or action, and a value that is no request", () => {
    for (const value of [undefined, null, "play", [], {}, { ...HEAD }]) {
      expect(parseMcpActionRequest(value)).toBeNull();
    }
    for (const tool of ["get_project", "constructor", "__proto__", ["open_export"]]) {
      expect(parse({ tool, action: "play" })).toBeNull();
    }
    for (const action of [undefined, "toggle", "Play", 1]) {
      expect(control({ action })).toBeNull();
      expect(edit({ action })).toBeNull();
    }
  });

  it("refuses the fields of another action", () => {
    for (const fields of [
      { action: "play", clipId: "c1" },
      { action: "pause", atMs: 0 },
      { action: "selectClip" },
      { action: "selectClip", clipId: "c1", atMs: 0 },
      { action: "seek", clipId: "c1" },
      { action: "seek", atMs: 0 },
      { action: "seek", clipId: "c1", atMs: -1 },
      { action: "seek", clipId: "c1", atMs: 0.5 },
      { action: "seek", clipId: "", atMs: 0 },
    ]) {
      expect(control(fields), JSON.stringify(fields)).toBeNull();
    }
    expect(parse({ tool: "select_segment" })).toBeNull();
    expect(parse({ tool: "select_segment", segmentId: ["s1"] })).toBeNull();
    expect(parse({ tool: "open_export", scope: "source" })).toBeNull();
    expect(parse({ tool: "open_export", scope: "all", path: "/tmp/a.mp4" })).toBeNull();
  });

  it("refuses an edit that is not complete or has a value outside its limits", () => {
    const ids = (count: number) => Array.from({ length: count }, (_, i) => `s${i}`);
    expect(
      edit({ action: "reorder", segmentIds: ids(MCP_MAX_REORDER_SEGMENTS) }),
    ).not.toBeNull();
    for (const fields of [
      { action: "create", start: START },
      { action: "create", start: START, end: END, segmentId: "s1" },
      { action: "create", start: START, end: { clipId: "c1" } },
      { action: "create", start: START, end: { ...END, sourceId: "a" } },
      { action: "create", start: START, end: { ...END, pts: 90_000 } },
      { action: "create", start: START, end: { ...END, pts: "090" } },
      { action: "create", start: START, end: { ...END, pts: "1.5" } },
      { action: "create", start: START, end: { ...END, pts: "9223372036854775808" } },
      { action: "create", start: START, end: END, name: 7 },
      { action: "create", start: START, end: END, name: "x".repeat(161) },
      { action: "update", segmentId: "s1" },
      { action: "update", name: "Intro" },
      { action: "update", segmentId: "s1", start: "0" },
      { action: "delete" },
      { action: "delete", segmentId: "s1", name: "Intro" },
      { action: "reorder" },
      { action: "reorder", segmentIds: [] },
      { action: "reorder", segmentIds: ["s1", "s1"] },
      { action: "reorder", segmentIds: ["s1", 2] },
      { action: "reorder", segmentIds: "s1" },
      { action: "reorder", segmentIds: ids(MCP_MAX_REORDER_SEGMENTS + 1) },
      { action: "undo", segmentId: "s1" },
    ]) {
      expect(edit(fields), JSON.stringify(fields).slice(0, 120)).toBeNull();
    }
  });
});
