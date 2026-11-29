import { describe, expect, it } from "vitest";
import type { InvokeFn } from "@/lib/ipc";
import { createCueTrace, CUE_TRACE_TEXT_LIMIT, fileNameOf } from "./cueTrace";

describe("the trace of the frame step cue (ADR 077)", () => {
  it("sends one event with its fields to the backend", () => {
    const calls: [string, Record<string, unknown> | undefined][] = [];
    const invoke = ((command: string, args?: Record<string, unknown>) => {
      calls.push([command, args]);
      return Promise.resolve(undefined);
    }) as InvokeFn;
    const trace = createCueTrace(invoke);

    trace("off", {
      reason: "laneFailed",
      target: 5545.123456,
      bad: Number.NaN,
      on: false,
      detail: "x".repeat(CUE_TRACE_TEXT_LIMIT) + "end",
      // A field cannot rename the event.
      event: "other",
    });

    expect(calls).toHaveLength(1);
    expect(calls[0]?.[0]).toBe("record_cue_trace");
    const sent = calls[0]?.[1]?.event as Record<string, unknown>;
    expect(sent.event).toBe("off");
    expect(sent.seq).toBe(1);
    expect(sent.reason).toBe("laneFailed");
    expect(sent.target).toBe(5545.123);
    expect(sent.bad).toBeNull();
    expect(sent.on).toBe(false);
    expect(String(sent.detail)).toHaveLength(CUE_TRACE_TEXT_LIMIT);
    expect(String(sent.detail).endsWith("end")).toBe(true);
  });

  it("numbers the events in the order that the page sends them", () => {
    const sent: unknown[] = [];
    const invoke = ((_command: string, args?: Record<string, unknown>) => {
      sent.push((args?.event as Record<string, unknown>).seq);
      return Promise.resolve(undefined);
    }) as InvokeFn;
    const trace = createCueTrace(invoke);
    trace("laneEnd", { seq: 99 });
    trace("off");
    expect(sent).toEqual([1, 2]);
  });

  it("cuts a long text without half of a surrogate pair", () => {
    let sent: Record<string, unknown> = {};
    const invoke = ((_command: string, args?: Record<string, unknown>) => {
      sent = args?.event as Record<string, unknown>;
      return Promise.resolve(undefined);
    }) as InvokeFn;
    // The cut falls inside the emoji, so its low half would be the first character.
    const detail = "\u{1F600}" + "y".repeat(CUE_TRACE_TEXT_LIMIT - 1);
    createCueTrace(invoke)("off", { detail });
    const text = String(sent.detail);
    expect(text).toBe("y".repeat(CUE_TRACE_TEXT_LIMIT - 1));
    expect(() => encodeURIComponent(text)).not.toThrow();
  });

  it("never fails its caller", async () => {
    const rejecting = (() => Promise.reject(new Error("no backend"))) as InvokeFn;
    const throwing = (() => {
      throw new Error("no bridge");
    }) as InvokeFn;
    expect(() => createCueTrace(rejecting)("on")).not.toThrow();
    expect(() => createCueTrace(throwing)("on")).not.toThrow();
    await Promise.resolve();
  });

  it("names a source by its file name only", () => {
    expect(fileNameOf("/Volumes/WD/rec/live.flv")).toBe("live.flv");
    expect(fileNameOf("C:\\rec\\live.flv")).toBe("live.flv");
    expect(fileNameOf("live.flv")).toBe("live.flv");
  });
});
