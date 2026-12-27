import { describe, expect, it, vi } from "vitest";
import { createPresetDraft } from "@/features/settings/presetDocument";
import { BACKEND_COMMANDS, type InvokeFn } from "@/lib/ipc";
import type { Pts } from "@/types/project";
import {
  createOutputSizeReader,
  needsOutputSize,
  outputSizeKey,
  withOutputSize,
  type OutputSizeRequest,
} from "./outputSize";

/** The request for one piece that ends at `out`. */
function request(out: number, size = 10): OutputSizeRequest {
  return {
    sources: [{ id: "a", path: "/media/a.ts", expectedRevision: { size, mtime: 1 } }],
    pieces: [{ sourceId: "a", inPts: "0" as Pts, outPts: String(out) as Pts }],
    segmentCount: 1,
    preset: { ...createPresetDraft("p", "P"), resolution: "source" },
  };
}

/** A reader over a fake of Rust, whose reads the test answers. */
function setup() {
  const reads: {
    sequence: number;
    answer: (reply: unknown) => Promise<void>;
    fail: () => Promise<void>;
  }[] = [];
  const stops: number[] = [];
  const settled = () => new Promise<void>((resolve) => setTimeout(resolve));
  const invoke = (command: string, args: Record<string, unknown>): Promise<unknown> => {
    if (command === BACKEND_COMMANDS.STOP_OUTPUT_SIZE) {
      stops.push(args.sequence as number);
      return Promise.resolve(null);
    }
    expect(command).toBe(BACKEND_COMMANDS.READ_OUTPUT_SIZE);
    return new Promise((resolve, reject) => {
      reads.push({
        sequence: (args.request as { sequence: number }).sequence,
        answer: (reply) => {
          resolve(reply);
          return settled();
        },
        fail: () => {
          reject(new Error("no answer"));
          return settled();
        },
      });
    });
  };
  const onBackgroundError = vi.fn();
  const reader = createOutputSizeReader({
    invoke: invoke as unknown as InvokeFn,
    now: () => 5,
    onBackgroundError,
  });
  const sizeOf = (wanted: OutputSizeRequest) =>
    reader.store.getState().answers.get(outputSizeKey(wanted));
  return { reader, reads, stops, onBackgroundError, sizeOf };
}

describe("the read of the output size (ADR 104)", () => {
  it("gives the size that Rust answers, or null for the size that the page knows", async () => {
    const { reader, reads, stops, sizeOf } = setup();
    reader.follow(request(1));
    expect(sizeOf(request(1))).toBeUndefined();
    await reads[0]?.answer({ w: 640, h: 480 });
    expect(sizeOf(request(1))).toEqual({ width: 640, height: 480 });
    reader.follow(request(2));
    await reads[1]?.answer(null);
    expect(sizeOf(request(2))).toBeNull();
    // Both reads had ended, so there was nothing to stop.
    expect(stops).toEqual([]);
  });

  it("reads the same pieces of the same file one time", async () => {
    const { reader, reads } = setup();
    reader.follow(request(1));
    // Another render, and another preset that keeps the resolution of the source.
    reader.follow({ ...request(1), preset: createPresetDraft("q", "Q") });
    expect(reads).toHaveLength(1);
    await reads[0]?.answer({ w: 640, h: 480 });
    reader.follow(request(2));
    reader.follow(request(1));
    reader.follow(null);
    reader.follow(request(1));
    expect(reads).toHaveLength(2);
    // Another revision of the file.
    reader.follow(request(1, 11));
    expect(reads).toHaveLength(3);
  });

  it("stops the read and ignores its answer when the pieces change or the dialog closes", async () => {
    const { reader, reads, stops, onBackgroundError, sizeOf } = setup();
    reader.follow(request(1));
    reader.follow(request(2));
    reader.follow(null);
    const [first, second] = reads;
    // Each number is larger than the one before, also when the clock stands still.
    expect([first?.sequence, stops[0], second?.sequence, stops[1]]).toEqual([
      5000, 5001, 5002, 5003,
    ]);
    await first?.answer({ w: 640, h: 480 });
    await second?.fail();
    expect(sizeOf(request(1))).toBeUndefined();
    expect(sizeOf(request(2))).toBeUndefined();
    expect(onBackgroundError).not.toHaveBeenCalled();
    reader.follow(null);
    expect(stops).toHaveLength(2);
  });

  it("changes nothing after a failure, and reads again at the next opening only", async () => {
    const { reader, reads, onBackgroundError, sizeOf } = setup();
    reader.follow(request(1));
    await reads[0]?.fail();
    reader.follow(request(2));
    await reads[1]?.answer({ w: 0, h: 480 });
    expect(onBackgroundError).toHaveBeenCalledTimes(2);
    expect(sizeOf(request(1))).toBeUndefined();
    expect(sizeOf(request(2))).toBeUndefined();
    reader.follow(request(1));
    expect(reads).toHaveLength(2);
    reader.follow(null);
    reader.follow(request(1));
    expect(reads).toHaveLength(3);
  });

  it("forgets an answer for a file without a revision when it follows nothing", async () => {
    for (const expectedRevision of [undefined, null]) {
      const { reader, reads, sizeOf } = setup();
      const unsure = {
        ...request(1),
        sources: request(1).sources.map((source) => ({ ...source, expectedRevision })),
      };
      reader.follow(unsure);
      await reads[0]?.answer({ w: 640, h: 480 });
      reader.follow(request(1));
      await reads[1]?.answer({ w: 640, h: 480 });
      // The same opening of the step.
      reader.follow(unsure);
      expect(reads).toHaveLength(2);
      expect(sizeOf(unsure)).toEqual({ width: 640, height: 480 });
      // The dialog closes. The next opening can lie beside an export, and the reader then follows
      // nothing, so the answer must be gone now.
      reader.follow(null);
      expect(sizeOf(unsure)).toBeUndefined();
      expect(sizeOf(request(1))).toEqual({ width: 640, height: 480 });
      reader.follow(unsure);
      expect(reads).toHaveLength(3);
    }
  });

  it("keeps the last 50 answers", async () => {
    const { reader, reads, sizeOf } = setup();
    for (let out = 1; out <= 51; out += 1) {
      reader.follow(request(out));
      await reads[out - 1]?.answer(null);
    }
    expect(sizeOf(request(1))).toBeUndefined();
    expect(sizeOf(request(2))).toBeNull();
    expect(sizeOf(request(51))).toBeNull();
  });
});

describe("outputSizeKey", () => {
  const source = (id: string, path: string) => ({ ...request(1).sources[0], id, path });
  const piece = (sourceId: string, inPts: string, outPts: string) => ({
    sourceId,
    inPts: inPts as Pts,
    outPts: outPts as Pts,
  });
  const two = (first: string, second: string): OutputSizeRequest => ({
    ...request(1),
    sources: [source(first, "/media/a.ts"), source(second, "/media/b.ts")],
    pieces: [piece(first, "0", "1"), piece(second, "0", "1")],
  });

  it("does not depend on the names of the sources", () => {
    expect(outputSizeKey(two("a", "b"))).toBe(outputSizeKey(two("c", "a")));
  });

  it("differs for another file, another source of a piece and another time", () => {
    const base = two("a", "b");
    const keys = [
      base,
      { ...base, sources: [source("a", "/media/a.ts"), source("b", "/media/c.ts")] },
      { ...base, pieces: [piece("a", "0", "1"), piece("a", "0", "1")] },
      { ...base, pieces: [piece("a", "0", "1"), piece("b", "0", "2")] },
    ].map(outputSizeKey);
    expect(new Set(keys).size).toBe(keys.length);
  });
});

describe("needsOutputSize", () => {
  const need = {
    showsSetup: true,
    streams: "videoAndAudio",
    preset: { resolution: "source" },
    exportRunLive: false,
  } as const;

  it("is true for an export with video at the resolution of the source", () => {
    expect(needsOutputSize(need)).toBe(true);
    expect(needsOutputSize({ ...need, streams: "videoOnly" })).toBe(true);
  });

  it("is false for all other setups and while an export runs", () => {
    expect(needsOutputSize({ ...need, showsSetup: false })).toBe(false);
    expect(needsOutputSize({ ...need, streams: "audioOnly" })).toBe(false);
    expect(needsOutputSize({ ...need, preset: null })).toBe(false);
    const custom = { resolution: { w: 1280, h: 720 } };
    expect(needsOutputSize({ ...need, preset: custom })).toBe(false);
    expect(needsOutputSize({ ...need, exportRunLive: true })).toBe(false);
  });
});

describe("withOutputSize", () => {
  it("replaces the size of the source, and nothing else", () => {
    const source = { width: 320, height: 180, audio: null };
    const size = { width: 640, height: 480 };
    expect(withOutputSize(source, size)).toEqual({ ...size, audio: null });
    expect(withOutputSize(source, null)).toBe(source);
    expect(withOutputSize(null, size)).toBeNull();
  });
});
