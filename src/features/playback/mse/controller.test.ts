import { describe, expect, it, vi } from "vitest";
import {
  CHROMIUM_SEEK_TAIL_SECONDS,
  createMseController,
  MAX_JOINED_BYTES,
  mimeTypeFor,
  type MseControllerEvents,
  type MseElementEvent,
  type MseEnvironment,
  type MseMediaSource,
  type MseSource,
  type MseSourceBuffer,
  type MseTimeRanges,
  type MseVideoElement,
} from "./controller";
import { Fmp4Scanner, parseFragments, parseMovie, type Fmp4Track } from "./fmp4";
import {
  box,
  concat,
  fragment,
  fromBase64,
  WINDOW_FTYP,
  WINDOW_MOOV,
} from "./testSupport";
import {
  PreviewWindowError,
  type WindowEnd,
  type WindowListener,
  type WindowOpened,
  type WindowRequest,
  type WindowSession,
} from "./windowClient";

/** The video track of the fixture `moov` counts 16000 ticks each second, the audio 48000. */
const VIDEO_TIMESCALE = 16000;
const AUDIO_TIMESCALE = 48000;
/** One frame at 25 fps, and one AAC frame. */
const FRAME_TICKS = 640;
const AAC_TICKS = 1024;
/** The source starts at 10 s, so media time 0 is 10 s of the source. */
const START = 10;
const MIME = 'video/mp4; codecs="avc1.4d400a,mp4a.40.2"';

const SOURCE: MseSource = {
  path: "/media/live.flv",
  size: 427000000,
  mtime: 1729000000,
  container: "flv",
  formatStartTime: null,
  videoStartSeconds: START,
  durationSeconds: 240,
  audio: "copy",
  audioCodec: "aac",
  audioStreamIndex: 1,
  videoStreamIndex: 2,
  pcm: true,
  rescanConfig: false,
};

type Span = [number, number];

function ranges(list: readonly Span[]): MseTimeRanges {
  return {
    length: list.length,
    start: (index) => list[index]?.[0] ?? Number.NaN,
    end: (index) => list[index]?.[1] ?? Number.NaN,
  };
}

function addRange(list: Span[], start: number, end: number): Span[] {
  const all = [...list, [start, end] as Span].sort((a, b) => a[0] - b[0]);
  const merged: Span[] = [];
  for (const span of all) {
    const last = merged[merged.length - 1];
    if (last !== undefined && span[0] <= last[1] + 1e-6) {
      last[1] = Math.max(last[1], span[1]);
    } else {
      merged.push([span[0], span[1]]);
    }
  }
  return merged;
}

function clip(list: readonly Span[], start: number, end: number): Span[] {
  return list.flatMap(([from, to]): Span[] =>
    to <= start || from >= end
      ? [[from, to]]
      : [
          ...(from < start ? [[from, start] as Span] : []),
          ...(to > end ? [[end, to] as Span] : []),
        ],
  );
}

function intersect(a: readonly Span[], b: readonly Span[]): Span[] {
  const result: Span[] = [];
  for (const [aStart, aEnd] of a) {
    for (const [bStart, bEnd] of b) {
      const start = Math.max(aStart, bStart);
      const end = Math.min(aEnd, bEnd);
      if (start < end) {
        result.push([start, end]);
      }
    }
  }
  return result;
}

/**
 * A SourceBuffer that parses what it gets: it keeps the ranges of each track and reports their
 * intersection as `buffered`, as browsers do. A box that does not parse counts as an error.
 */
class FakeSourceBuffer implements MseSourceBuffer {
  updating = false;
  mode: AppendMode = "sequence";
  timestampOffset = 0;
  video: Span[] = [];
  audio: Span[] = [];
  appended: number[] = [];
  removed: Span[] = [];
  aborts = 0;
  errors = 0;
  types: string[] = [];
  quotaErrors = 0;
  log: string[] = [];
  /** True from a video fragment in front of 0 up to the next keyframe. A browser drops both. */
  private drops = false;
  private scanner = new Fmp4Scanner();
  private tracks: Fmp4Track[] = [];
  private listeners = new Set<() => void>();

  constructor(private readonly owner: FakeMediaSource) {}

  get buffered(): MseTimeRanges {
    return ranges(
      this.tracks.some((track) => track.kind === "audio")
        ? intersect(this.video, this.audio)
        : this.video,
    );
  }

  appendBuffer(data: Uint8Array<ArrayBuffer>): void {
    if (this.quotaErrors > 0) {
      this.quotaErrors--;
      throw new DOMException("The buffer is full.", "QuotaExceededError");
    }
    this.appended.push(data.byteLength);
    this.log.push(`append ${data.byteLength}`);
    this.reopen();
    try {
      for (const found of this.scanner.push(data)) {
        if (found.type === "moov" && found.bytes !== null) {
          this.tracks = parseMovie(found.bytes);
        } else if (found.type === "moof" && found.bytes !== null) {
          for (const item of parseFragments(found.bytes, this.tracks)) {
            const track = this.tracks.find(
              (candidate) => candidate.id === item.trackId,
            );
            if (track === undefined || item.duration === null) {
              this.errors++;
              continue;
            }
            const start =
              item.presentationTime / track.timescale + this.timestampOffset;
            const end = start + item.duration / track.timescale;
            if (track.kind === "video") {
              this.drops = start < 0 || (this.drops && item.sync !== true);
              if (!this.drops) {
                this.video = addRange(this.video, start, end);
              }
            } else {
              this.audio = addRange(this.audio, start, end);
            }
          }
        } else if (found.type !== "ftyp" && found.type !== "mdat") {
          this.errors++;
        }
      }
    } catch {
      this.errors++;
      this.scanner = new Fmp4Scanner();
    }
    this.updating = true;
  }

  remove(start: number, end: number): void {
    this.removed.push([start, end]);
    this.log.push(`remove ${start} ${end}`);
    this.reopen();
    this.video = clip(this.video, start, end);
    this.audio = clip(this.audio, start, end);
    this.updating = true;
  }

  abort(): void {
    if (this.owner.readyState !== "open") {
      throw new DOMException("The source is not open.", "InvalidStateError");
    }
    this.aborts++;
    this.log.push("abort");
    this.scanner = new Fmp4Scanner();
  }

  /** As in browsers, a change of the type drops an unfinished box. */
  changeType(type: string): void {
    this.types.push(type);
    this.log.push("changeType");
    this.scanner = new Fmp4Scanner();
  }

  addEventListener(_type: "updateend", listener: () => void): void {
    this.listeners.add(listener);
  }

  removeEventListener(_type: "updateend", listener: () => void): void {
    this.listeners.delete(listener);
  }

  /** Ends the running operation, as the browser does with `updateend`. */
  finish(): void {
    this.updating = false;
    for (const listener of [...this.listeners]) {
      listener();
    }
  }

  /** Ends every queued operation. */
  drain(): void {
    for (let count = 0; this.updating && count < 1000; count++) {
      this.finish();
    }
  }

  private reopen(): void {
    if (this.owner.readyState === "ended") {
      this.owner.readyState = "open";
    }
  }
}

class FakeMediaSource implements MseMediaSource {
  readyState: ReadyState = "closed";
  duration = Number.NaN;
  buffers: FakeSourceBuffer[] = [];
  types: string[] = [];
  ends = 0;
  private listeners = new Set<() => void>();

  addSourceBuffer(type: string): MseSourceBuffer {
    this.types.push(type);
    const buffer = new FakeSourceBuffer(this);
    this.buffers.push(buffer);
    return buffer;
  }

  endOfStream(): void {
    this.ends++;
    this.readyState = "ended";
  }

  addEventListener(_type: "sourceopen", listener: () => void): void {
    this.listeners.add(listener);
  }

  removeEventListener(_type: "sourceopen", listener: () => void): void {
    this.listeners.delete(listener);
  }

  open(): void {
    this.readyState = "open";
    for (const listener of [...this.listeners]) {
      listener();
    }
  }
}

class FakeElement implements MseVideoElement {
  src = "";
  currentTime = 0;
  seeking = false;
  paused = true;
  readyState = 4;
  loads = 0;
  private listeners = new Map<MseElementEvent, Set<() => void>>();

  removeAttribute(): void {
    this.src = "";
  }

  load(): void {
    this.loads++;
  }

  addEventListener(type: MseElementEvent, listener: () => void): void {
    const set = this.listeners.get(type) ?? new Set();
    set.add(listener);
    this.listeners.set(type, set);
  }

  removeEventListener(type: MseElementEvent, listener: () => void): void {
    this.listeners.get(type)?.delete(listener);
  }

  fire(type: MseElementEvent): void {
    for (const listener of [...(this.listeners.get(type) ?? [])]) {
      listener();
    }
  }

  listenerCount(): number {
    return [...this.listeners.values()].reduce((total, set) => total + set.size, 0);
  }

  /** A seek of the store. */
  seek(time: number): void {
    this.currentTime = time;
    this.seeking = true;
    this.fire("seeking");
  }

  /** The playback moves to `time`. */
  play(time: number): void {
    this.currentTime = time;
    this.seeking = false;
    this.paused = false;
    this.readyState = 4;
    this.fire("timeupdate");
  }

  /** The playback stops for data at `time`. */
  stall(time: number): void {
    this.currentTime = time;
    this.seeking = false;
    this.paused = false;
    this.readyState = 2;
    this.fire("waiting");
  }
}

/** One requested window, with the controls of its fake session. */
interface FakeWindow {
  readonly request: WindowRequest;
  readonly listener: WindowListener;
  readonly acks: number[];
  closed: boolean;
  open: (opened?: Partial<WindowOpened>) => Promise<void>;
  refuse: (error: unknown) => Promise<void>;
  send: (bytes: Uint8Array) => void;
  end: (end?: Partial<WindowEnd>) => void;
}

const END: WindowEnd = {
  status: "complete",
  reachedEnd: false,
  next: null,
  bytesRead: 1000,
  nonMonotonic: false,
  damaged: false,
  detail: null,
};

async function flush(): Promise<void> {
  for (let count = 0; count < 5; count++) {
    await Promise.resolve();
  }
}

function setup(options?: {
  source?: Partial<MseSource>;
  supported?: (type: string) => boolean;
  /** The seek tail of the web view: Chromium by default. */
  seekTail?: number;
}) {
  const mediaSource = new FakeMediaSource();
  const element = new FakeElement();
  const windows: FakeWindow[] = [];
  const revoked: string[] = [];
  const environment: MseEnvironment = {
    createMediaSource: () => ({ source: mediaSource, url: "blob:preview" }),
    revokeObjectUrl: (url) => revoked.push(url),
    isTypeSupported: options?.supported ?? (() => true),
    seekTailSeconds: options?.seekTail ?? CHROMIUM_SEEK_TAIL_SECONDS,
    openWindow: (request, listener) => {
      let resolve: (opened: WindowOpened) => void = () => undefined;
      let reject: (error: unknown) => void = () => undefined;
      const opened = new Promise<WindowOpened>((onResolve, onReject) => {
        resolve = onResolve;
        reject = onReject;
      });
      const record: FakeWindow = {
        request,
        listener,
        acks: [],
        closed: false,
        open: async (values) => {
          resolve({
            windowId: windows.length,
            method: "table",
            nonMonotonic: false,
            firstKeyframePtsMs: null,
            pcmStartSeconds: null,
            seekSeconds: null,
            ...values,
          });
          await flush();
        },
        refuse: async (error) => {
          reject(error);
          await flush();
        },
        send: (bytes) => {
          if (!record.closed) {
            listener.onChunk(new Uint8Array(bytes));
          }
        },
        end: (values) => {
          if (!record.closed) {
            listener.onEnd({ ...END, ...values });
          }
        },
      };
      const session: WindowSession = {
        opened,
        ack: (bytes) => {
          if (!record.closed) {
            record.acks.push(bytes);
          }
        },
        close: () => {
          record.closed = true;
        },
        isClosed: () => record.closed,
      };
      windows.push(record);
      return session;
    },
  };
  const events = {
    onExpectedFirstFrame: vi.fn<MseControllerEvents["onExpectedFirstFrame"]>(),
    onFirstFrameMismatch: vi.fn<MseControllerEvents["onFirstFrameMismatch"]>(),
    onGap: vi.fn<MseControllerEvents["onGap"]>(),
    onNonMonotonic: vi.fn<MseControllerEvents["onNonMonotonic"]>(),
    onAudioOmitted: vi.fn<MseControllerEvents["onAudioOmitted"]>(),
    onFailure: vi.fn<MseControllerEvents["onFailure"]>(),
    onPcm: vi.fn<NonNullable<MseControllerEvents["onPcm"]>>(),
    onPcmEnd: vi.fn<NonNullable<MseControllerEvents["onPcmEnd"]>>(),
    onSeekDataArrived: vi.fn<NonNullable<MseControllerEvents["onSeekDataArrived"]>>(),
    onBufferedSeek: vi.fn<NonNullable<MseControllerEvents["onBufferedSeek"]>>(),
  };
  const controller = createMseController(
    element,
    { ...SOURCE, ...options?.source },
    environment,
    events,
  );
  return {
    mediaSource,
    element,
    windows,
    revoked,
    events,
    controller,
    buffer: () => mediaSource.buffers[0],
    last: () => windows[windows.length - 1],
  };
}

/** The targets of the seeks over a gap, to the microsecond. */
function gapSeeks(events: { onGap: { mock: { calls: number[][] } } }): number[] {
  return events.onGap.mock.calls.map(([time]) => Math.round((time ?? 0) * 1e6) / 1e6);
}

/** The init segment of a window. */
function init(): Uint8Array {
  return concat(WINDOW_FTYP, fromBase64(WINDOW_MOOV));
}

/**
 * Media that starts at `from` and lasts `seconds`, in fragments of 2 s with a keyframe every
 * `gop` seconds. `audioLag` moves the audio after the video.
 */
function media(
  from: number,
  seconds: number,
  options: {
    gop?: number;
    audioLag?: number;
    audio?: boolean;
    keyframes?: boolean;
  } = {},
): Uint8Array {
  const gop = options.gop ?? 2;
  const parts: Uint8Array[] = [];
  for (let time = from; time < from + seconds - 1e-9; time += 2) {
    const length = Math.min(2, from + seconds - time);
    const frames = Math.round(length * 25);
    const phase = (time / gop) % 1;
    const sync = options.keyframes !== false && (phase < 1e-6 || phase > 1 - 1e-6);
    const audioStart = time + (options.audioLag ?? 0);
    parts.push(
      fragment(
        {
          id: 1,
          decodeTime: Math.round((time + START) * VIDEO_TIMESCALE),
          duration: FRAME_TICKS,
          count: frames,
          sync,
        },
        options.audio === false
          ? undefined
          : {
              id: 2,
              decodeTime: Math.round((audioStart + START) * AUDIO_TIMESCALE),
              duration: AAC_TICKS,
              count: Math.round((length * AUDIO_TIMESCALE) / AAC_TICKS),
            },
      ),
      box("mdat", new Uint8Array(64)),
    );
  }
  return concat(...parts);
}

/** A fragment that does not parse, so its frames stay unknown. */
function damagedFragment(): Uint8Array {
  return box("moof", box("traf", box("tfhd"), box("tfdt")));
}

/** Media data that no fragment names, to make a piece large. */
function filler(size: number): Uint8Array {
  return box("mdat", new Uint8Array(size));
}

/**
 * A fragment of the pictures `shown`, in decode order, at 25 pictures per second. The decode
 * time of the first one is the start of the picture `decode`.
 */
function pictures(decode: number, shown: readonly number[], sync = false): Uint8Array {
  return concat(
    fragment({
      id: 1,
      decodeTime: START * VIDEO_TIMESCALE + decode * FRAME_TICKS,
      duration: FRAME_TICKS,
      count: shown.length,
      sync,
      offsets: shown.map((picture, index) => (picture - decode - index) * FRAME_TICKS),
    }),
    box("mdat", new Uint8Array(64)),
  );
}

/** The numbers of the pictures from `from` on whose starts the controller gives. */
function picturesFrom(
  controller: { frameStarts: () => readonly number[] },
  from: number,
): number[] {
  return controller
    .frameStarts()
    .map((time) => Math.round(time * 25))
    .filter((picture) => picture >= from);
}

/** Opens the source and delivers a first window with media from `from` for `seconds`. */
function playing(
  from = 0,
  seconds = 30,
  options?: Parameters<typeof setup>[0],
  mediaOptions?: Parameters<typeof media>[2],
) {
  const harness = setup(options);
  harness.mediaSource.open();
  harness.last().send(concat(init(), media(from, seconds, mediaOptions)));
  harness.buffer().drain();
  return harness;
}

describe("mimeTypeFor", () => {
  const track = { timescale: 1, defaultDuration: 0, defaultFlags: null };

  it("names the video and the audio codec, in that order", () => {
    expect(
      mimeTypeFor([
        { ...track, id: 2, kind: "audio", codec: "mp4a.40.2" },
        { ...track, id: 1, kind: "video", codec: "avc1.64001f" },
      ]),
    ).toBe('video/mp4; codecs="avc1.64001f,mp4a.40.2"');
  });

  it("has no type without a video track or with an unknown codec", () => {
    expect(mimeTypeFor([{ ...track, id: 1, kind: "audio", codec: "opus" }])).toBeNull();
    expect(mimeTypeFor([{ ...track, id: 1, kind: "video", codec: null }])).toBeNull();
  });
});

describe("createMseController", () => {
  describe("the first window", () => {
    it("opens the MediaSource, sets its duration, and requests the start of the file", () => {
      const { element, mediaSource, windows } = setup({
        source: { rescanConfig: true },
      });
      expect(element.src).toBe("blob:preview");
      expect(windows).toHaveLength(0);

      mediaSource.open();
      expect(mediaSource.duration).toBe(240);
      expect(windows[0]?.request).toEqual({
        path: SOURCE.path,
        size: SOURCE.size,
        mtime: SOURCE.mtime,
        lane: "video",
        container: "flv",
        start: { kind: "fileStart" },
        formatStartTime: null,
        audio: "copy",
        audioCodec: "aac",
        pcm: true,
        rescanConfig: false,
      });
    });

    it("scans for configurations before the first window that serves a seek only", () => {
      const { element, windows } = playing(0, 30, { source: { rescanConfig: true } });
      element.seek(100);
      element.seek(200);
      expect(windows.map((window) => window.request.rescanConfig)).toEqual([
        false,
        true,
        false,
      ]);
    });

    it("creates the SourceBuffer from the moov and appends what it held", () => {
      const { mediaSource, buffer, last } = setup();
      mediaSource.open();
      const bytes = init();
      last().send(bytes.subarray(0, 10));
      expect(mediaSource.buffers).toHaveLength(0);
      last().send(bytes.subarray(10));

      expect(mediaSource.types).toEqual([MIME]);
      expect(buffer().mode).toBe("segments");
      expect(buffer().timestampOffset).toBe(-START);
      // The held piece goes first, and the second waits for the end of the first.
      expect(buffer().appended).toEqual([10]);
      buffer().finish();
      expect(buffer().appended).toEqual([10, bytes.byteLength - 10]);
      buffer().finish();
      expect(last().acks).toEqual([10, bytes.byteLength - 10]);
      expect(buffer().errors).toBe(0);
    });

    it("reports the media time of the first frame before it appends the fragment", () => {
      const { mediaSource, buffer, last, events } = setup();
      mediaSource.open();
      last().send(init());
      buffer().drain();
      const appended = buffer().appended.length;
      last().send(media(0.08, 2));
      expect(events.onExpectedFirstFrame).toHaveBeenCalledTimes(1);
      expect(events.onExpectedFirstFrame.mock.calls[0]?.[0]).toBeCloseTo(0.08, 9);
      expect(buffer().appended).toHaveLength(appended + 1);
      last().send(media(2.08, 2));
      expect(events.onExpectedFirstFrame).toHaveBeenCalledTimes(1);
    });

    it("reports a first keyframe tag that the first sample does not match", async () => {
      const matching = setup();
      matching.mediaSource.open();
      matching.last().send(concat(init(), media(0.08, 2)));
      await matching.last().open({ firstKeyframePtsMs: 10080 });
      expect(matching.events.onFirstFrameMismatch).not.toHaveBeenCalled();

      const other = setup();
      other.mediaSource.open();
      await other.last().open({ firstKeyframePtsMs: 10120 });
      other.last().send(concat(init(), media(0.08, 2)));
      expect(other.events.onFirstFrameMismatch).toHaveBeenCalledTimes(1);
    });

    it("asks for a seek over a gap before the first frame", () => {
      const { events } = playing(0.08, 30);
      expect(gapSeeks(events)).toEqual([0.08]);
    });

    it("takes the first keyframe at or after 0 as the first frame", () => {
      // The browser drops the first keyframe and the frames up to the keyframe at 2 s.
      for (const [first, seconds] of [
        [-0.2, 2.2],
        [-1 / VIDEO_TIMESCALE, 2],
      ] as const) {
        const start = concat(media(first, seconds), media(2, 28));
        const { element, mediaSource, last, windows, buffer, events } = setup();
        mediaSource.open();
        last().send(concat(init(), start));
        buffer().drain();
        expect(events.onExpectedFirstFrame.mock.calls).toEqual([[2]]);
        expect(gapSeeks(events)).toEqual([2]);

        // Home, while that frame is buffered, and again when a new window has to deliver it.
        element.seek(20);
        element.seek(0);
        expect(windows).toHaveLength(1);
        expect(gapSeeks(events)).toEqual([2, 2]);
        element.seek(100);
        element.seek(0);
        buffer().drain();
        expect(windows).toHaveLength(3);
        last().send(concat(init(), start));
        buffer().drain();
        expect(gapSeeks(events)).toEqual([2, 2, 2]);
      }
    });

    it("reads the gap from the video, not from the later start of the audio", () => {
      // The audio starts 0.28 s after the video, so `buffered` starts at 0.28 s.
      const { events, buffer } = playing(0, 30, undefined, { audioLag: 0.28 });
      expect(buffer().buffered.start(0)).toBeCloseTo(0.28, 6);
      expect(events.onGap).not.toHaveBeenCalled();

      const late = playing(0.08, 30, undefined, { audioLag: 0.28 });
      expect(gapSeeks(late.events)).toEqual([0.08]);
    });
  });

  describe("the codecs", () => {
    it("stops when the web view refuses the video", () => {
      const { mediaSource, last, events } = setup({ supported: () => false });
      mediaSource.open();
      last().send(init());
      expect(events.onFailure).toHaveBeenCalledWith({
        kind: "codecRejected",
        type: MIME,
      });
      expect(last().closed).toBe(true);
    });

    it("transcodes refused audio, and leaves it out when that is refused too", () => {
      const { mediaSource, windows, events } = setup({
        supported: (type) => !type.includes("mp4a"),
      });
      mediaSource.open();
      windows[0]?.send(init());
      expect(windows).toHaveLength(2);
      expect(windows[0]?.closed).toBe(true);
      expect(windows[1]?.request).toMatchObject({
        audio: "transcode",
        start: { kind: "fileStart" },
      });

      windows[1]?.send(init());
      expect(windows).toHaveLength(3);
      expect(windows[2]?.request).toMatchObject({ audio: "omit", pcm: false });
      expect(events.onAudioOmitted).toHaveBeenCalledTimes(1);
    });

    it("leaves the audio out when its transcode fails before any output", () => {
      const { mediaSource, windows, events } = setup({
        source: { audio: "transcode" },
      });
      mediaSource.open();
      windows[0]?.end({ status: "failed", detail: "Decoder not found" });
      expect(windows).toHaveLength(2);
      expect(windows[1]?.request.audio).toBe("omit");
      expect(events.onAudioOmitted).toHaveBeenCalledTimes(1);
      expect(events.onFailure).not.toHaveBeenCalled();
    });

    /** The init segment of a window whose video is H.264 High at level 1.0. */
    function highProfileInit(): Uint8Array {
      const moov = fromBase64(WINDOW_MOOV);
      const avcC = moov.findIndex(
        (_, index) =>
          String.fromCharCode(...moov.subarray(index, index + 4)) === "avcC",
      );
      moov[avcC + 5] = 0x64;
      return concat(WINDOW_FTYP, moov);
    }

    it("changes the type of the SourceBuffer for a window with another profile", () => {
      const { buffer, last, element } = playing();
      element.seek(100);
      last().send(highProfileInit());
      buffer().drain();
      expect(buffer().types).toEqual(['video/mp4; codecs="avc1.64400a,mp4a.40.2"']);
    });

    // Rust puts a header into a window where the size of the pictures changes, and it sends that
    // header as a message of its own (ADR 103).
    it("goes on behind a header inside a window, with its type and all of its frames", () => {
      const { buffer, last, controller, events } = playing(0, 8);
      const header = highProfileInit();
      const behind = media(8, 4);
      last().send(header);
      last().send(behind);
      buffer().drain();
      expect(buffer().log.slice(-3)).toEqual([
        "changeType",
        `append ${header.byteLength}`,
        `append ${behind.byteLength}`,
      ]);
      expect(buffer().types).toEqual(['video/mp4; codecs="avc1.64400a,mp4a.40.2"']);
      expect(buffer().errors).toBe(0);
      expect(buffer().video).toEqual([[0, 12]]);
      expect(controller.frameStarts()).toHaveLength(12 * 25);
      // The page acknowledges the header too.
      expect(last().acks.slice(-2)).toEqual([header.byteLength, behind.byteLength]);
      expect(events.onExpectedFirstFrame).toHaveBeenCalledTimes(1);
      expect(events.onFailure).not.toHaveBeenCalled();
    });

    it("takes the header of the start of the file again with each next window", () => {
      const { buffer, last, windows, element } = playing(0, 40, {
        source: {
          container: "mpegTs",
          formatStartTime: { n: START, d: 1 },
          pcm: false,
        },
      });
      last().send(highProfileInit());
      last().send(media(40, 20));
      last().end();
      buffer().drain();
      element.play(35);
      expect(windows).toHaveLength(2);
      // The second window starts in front of the end of the first one, and behind the change.
      last().send(init());
      last().send(highProfileInit());
      last().send(media(54, 20));
      buffer().drain();
      const high = 'video/mp4; codecs="avc1.64400a,mp4a.40.2"';
      expect(buffer().types).toEqual([high, MIME, high]);
      expect(buffer().errors).toBe(0);
      // The page removed what lies more than 20 s behind the position, up to a keyframe.
      expect(buffer().video).toEqual([[14, 74]]);
    });

    it("appends what a window by time holds back before a change of the type", () => {
      const { buffer, last, element } = playing(0, 64, {
        source: { container: "matroska" },
      });
      last().end();
      buffer().drain();
      element.play(40);
      buffer().drain();
      buffer().log = [];
      const first = concat(init(), media(58, 2));
      const header = highProfileInit();
      const behind = media(60, 6);
      for (const piece of [first, header, behind]) {
        last().send(piece);
      }
      buffer().drain();
      expect(buffer().log).toEqual([
        `append ${first.byteLength}`,
        "changeType",
        `append ${header.byteLength + behind.byteLength}`,
      ]);
      expect(buffer().errors).toBe(0);
    });

    it("counts the bytes of a window by time over a change of the type", () => {
      const { buffer, last, element } = playing(0, 64, {
        source: { container: "matroska" },
      });
      last().end();
      buffer().drain();
      element.play(40);
      buffer().drain();
      buffer().log = [];
      const half = filler(MAX_JOINED_BYTES / 2);
      const first = concat(init(), media(58, 2), half);
      const second = concat(highProfileInit(), media(60, 2), half);
      const rest = media(62, 1);
      for (const piece of [first, second, rest]) {
        last().send(piece);
      }
      buffer().drain();
      expect(buffer().log).toEqual([
        `append ${first.byteLength}`,
        "changeType",
        `append ${second.byteLength}`,
        `append ${rest.byteLength}`,
      ]);
    });

    it("changes the type before the first header of a window by time, also in two pieces", () => {
      const { buffer, last, element } = playing(0, 64, {
        source: { container: "matroska" },
      });
      last().end();
      buffer().drain();
      element.play(40);
      buffer().drain();
      buffer().log = [];
      const bytes = concat(highProfileInit(), media(58, 8));
      last().send(bytes.subarray(0, 10));
      last().send(bytes.subarray(10));
      buffer().drain();
      expect(buffer().log).toEqual(["changeType", `append ${bytes.byteLength}`]);
      expect(buffer().errors).toBe(0);
    });

    it("changes the type again after a seek dropped a queued change", () => {
      const { buffer, last, element } = playing();
      element.seek(100);
      // The change waits behind the remove, and the next seek drops it.
      last().send(highProfileInit());
      element.seek(200);
      last().send(highProfileInit());
      buffer().drain();
      expect(buffer().types).toEqual(['video/mp4; codecs="avc1.64400a,mp4a.40.2"']);
    });
  });

  describe("seeks", () => {
    it("does nothing for a target in the delivered video", () => {
      const { element, windows } = playing();
      element.seek(12);
      element.seek(30);
      expect(windows).toHaveLength(1);
    });

    it("waits for the running window when it delivers the target soon", () => {
      const { element, windows } = playing();
      element.seek(35);
      expect(windows).toHaveLength(1);
    });

    it("serves a waiting seek when the running window stops before its target", () => {
      const { element, windows, last, buffer } = playing();
      element.seek(35);
      expect(windows).toHaveLength(1);
      // The window stops at its byte limit, in front of the keyframe at 30 s.
      last().end({ next: { offset: 900000, ptsMs: 40067 } });
      buffer().drain();
      expect(windows).toHaveLength(2);
      expect(windows[1]?.request.start).toEqual({
        kind: "resume",
        offset: 900000,
        ptsMs: 40067,
      });
    });

    it("starts a window once at a waiting seek that the next window does not serve", () => {
      const { element, windows, last, buffer, events } = playing(0, 30);
      element.seek(35);
      // The window read past the target, but the target lies in a hole of the data, farther
      // than the gap limit from the next frame, and the source can have frames there.
      last().send(damagedFragment());
      buffer().drain();
      last().send(media(51, 4));
      buffer().drain();
      last().end({ next: { offset: 900000, ptsMs: 65067 } });
      buffer().drain();
      expect(windows).toHaveLength(2);
      expect(windows[1]?.request.start).toEqual({ kind: "time", seconds: 45 });
      // The window at the target delivers the same hole, and the page does not ask again.
      events.onGap.mockClear();
      last().send(concat(init(), media(51, 4)));
      buffer().drain();
      last().end({ next: { offset: 900000, ptsMs: 65067 } });
      buffer().drain();
      expect(windows).toHaveLength(2);
      expect(events.onGap).not.toHaveBeenCalled();
    });

    it("asks for the seek over a hole that the running window left, and starts no window", () => {
      const { element, windows, last, buffer, events } = playing(0, 30);
      events.onGap.mockClear();
      element.seek(35);
      last().send(media(36, 4));
      expect(events.onGap).not.toHaveBeenCalled();
      buffer().drain();
      expect(gapSeeks(events)).toEqual([36]);
      // The seek over the gap replaces the waiting seek, so the end of the window starts no
      // window at the target.
      last().end({ next: { offset: 900000, ptsMs: 50067 } });
      buffer().drain();
      expect(windows).toHaveLength(1);
      expect(gapSeeks(events)).toEqual([36]);
    });

    it("serves no waiting seek after a window that another request canceled", () => {
      const { element, windows, last, buffer } = playing();
      element.seek(35);
      last().end({ status: "canceled" });
      buffer().drain();
      expect(windows).toHaveLength(1);
    });

    it("serves no seek that ended", () => {
      const { element, windows, last, buffer } = playing(0, 40);
      element.seek(45);
      element.fire("seeked");
      last().end({ next: { offset: 900000, ptsMs: 50067 } });
      buffer().drain();
      expect(windows).toHaveLength(1);
    });

    it("lets the browser end a waiting seek after the last window of the file", () => {
      const { element, windows, last, buffer, mediaSource } = playing(0, 40);
      element.seek(45);
      last().end({ reachedEnd: true });
      buffer().drain();
      expect(windows).toHaveLength(1);
      expect(mediaSource.readyState).toBe("ended");
    });

    it("serves no seek that another seek replaced", () => {
      const { element, windows, last, buffer } = playing(0, 40);
      element.seek(45);
      // The next seek lands in the data, more than 30 s before its end.
      element.seek(5);
      last().end({ next: { offset: 900000, ptsMs: 50067 } });
      buffer().drain();
      expect(windows).toHaveLength(1);
    });

    it("reports the data of a seek that began with no video at its target", () => {
      const { element, windows, buffer, events } = playing();
      element.seek(12);
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
      element.seek(100);
      expect(windows).toHaveLength(2);
      buffer().drain();
      windows[1]?.send(concat(init(), media(100, 2)));
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
      buffer().drain();
      expect(events.onSeekDataArrived.mock.calls).toEqual([[100, true]]);
      // Once for each seek.
      windows[1]?.send(media(102, 2));
      buffer().drain();
      expect(events.onSeekDataArrived).toHaveBeenCalledTimes(1);
    });

    it("reports a seek into the appended video, and no seek that waits for its data", () => {
      const { element, windows, buffer, events } = playing();
      element.seek(12);
      element.seek(11.98);
      // One 90 kHz tick before the keyframe of 12 s.
      element.seek(11.999989);
      // A keyframe every 2 s: the decode of 11.98 s starts at the keyframe of 10 s, and so does
      // the decode of a target one tick before the next keyframe.
      expect(
        events.onBufferedSeek.mock.calls.map(([time, after, decode]) => [
          time,
          after,
          Math.round((decode ?? -1) * 1e6) / 1e6,
        ]),
      ).toEqual([
        [12, true, 0],
        [11.98, true, 1.98],
        [11.999989, true, 1.999989],
      ]);
      // A target that the running window delivers soon, and a target outside the data, wait
      // for their data, so the late repair serves them (onSeekDataArrived).
      element.seek(35);
      element.seek(100);
      expect(windows).toHaveLength(2);
      buffer().drain();
      windows[1]?.send(concat(init(), media(100, 2)));
      buffer().drain();
      expect(events.onBufferedSeek).toHaveBeenCalledTimes(3);
      expect(events.onSeekDataArrived.mock.calls).toEqual([[100, true]]);
    });

    it("reports a seek at the end of the buffered data with no video after it", () => {
      const { element, events } = playing(0, 30);
      // The appended video ends at 30 s, and the next window has not delivered more, so a
      // repair prefers the side before the target.
      element.seek(29.995);
      // 20 ms before the end, video follows the target.
      element.seek(29.98);
      expect(events.onBufferedSeek).toHaveBeenCalledTimes(2);
      const reports = events.onBufferedSeek.mock.calls;
      expect(reports.map(([time, after]) => [time, after])).toEqual([
        [29.995, false],
        [29.98, true],
      ]);
      expect(reports[1]?.[2]).toBeCloseTo(1.98, 9);
    });

    it("reports no seek into video that the buffered ranges do not hold", () => {
      // The audio ends 0.5 s before the video, so the buffered ranges end at 29.5 s, and the
      // browser waits for more data at a target after that.
      const { element, events } = playing(0, 30, undefined, { audioLag: -0.5 });
      element.seek(29.7);
      expect(events.onBufferedSeek).not.toHaveBeenCalled();
      element.seek(29.4);
      expect(events.onBufferedSeek).toHaveBeenCalledTimes(1);
    });

    it("reports the data of a seek that waited for the running window", () => {
      const { element, last, buffer, events } = playing();
      element.seek(35);
      last().send(media(30, 6));
      buffer().drain();
      expect(events.onSeekDataArrived.mock.calls).toEqual([[35, true]]);
    });

    it("reports the data of a waiting seek after the page restarted it", () => {
      const { element, windows, last, buffer, events } = playing(0, 30);
      element.seek(35);
      // The window read past the target, but the target lies in a hole where the source can have
      // frames, so the page restarts.
      last().send(damagedFragment());
      buffer().drain();
      last().send(media(51, 4));
      buffer().drain();
      last().end({ next: { offset: 900000, ptsMs: 65067 } });
      buffer().drain();
      expect(windows).toHaveLength(2);
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
      last().send(concat(init(), media(34, 4)));
      buffer().drain();
      expect(events.onSeekDataArrived.mock.calls).toEqual([[35, true]]);
    });

    it("reports at the end of the file only when video lies before the target", () => {
      const { element, windows, buffer, events } = playing();
      element.seek(100.004);
      buffer().drain();
      // One frame of 5 ms at 100 s, so no video lies 10 ms before or after the target.
      const short = fragment(
        {
          id: 1,
          decodeTime: Math.round((100 + START) * VIDEO_TIMESCALE),
          duration: Math.round(0.005 * VIDEO_TIMESCALE),
          count: 1,
          sync: true,
        },
        {
          id: 2,
          decodeTime: Math.round((100 + START) * AUDIO_TIMESCALE),
          duration: Math.round(0.005 * AUDIO_TIMESCALE),
          count: 1,
        },
      );
      windows[1]?.send(concat(init(), short, box("mdat", new Uint8Array(64))));
      buffer().drain();
      windows[1]?.end({ reachedEnd: true });
      buffer().drain();
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
    });

    it("reports nothing for a target before the first frame of the file", () => {
      const { element, buffer, events } = playing(0.08, 30);
      element.seek(0);
      buffer().drain();
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
    });

    it("waits for video after the target, or for the end of the file", () => {
      const { element, windows, buffer, events } = playing();
      element.seek(100);
      buffer().drain();
      windows[1]?.send(concat(init(), media(98, 2)));
      buffer().drain();
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
      windows[1]?.end({ reachedEnd: true });
      buffer().drain();
      // No video follows the target, so the repair seeks before it first.
      expect(events.onSeekDataArrived.mock.calls).toEqual([[100, false]]);
    });

    it("reports no data of a seek that a newer seek replaced", () => {
      const { element, last, buffer, events } = playing();
      element.seek(35);
      element.seek(12);
      last().send(media(30, 6));
      buffer().drain();
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
    });

    it("drops the data and starts a window at a target that no window delivers", () => {
      const { element, windows, buffer } = playing();
      element.seek(100);
      expect(windows).toHaveLength(2);
      expect(windows[0]?.closed).toBe(true);
      expect(windows[1]?.request.start).toEqual({ kind: "time", seconds: 110 });
      expect(buffer().log.slice(-2)).toEqual(["abort", "remove 0 Infinity"]);

      // The output of the stopped window goes nowhere, also when it bypasses the session.
      windows[0]?.listener.onChunk(new Uint8Array(media(30, 2)));
      buffer().drain();
      expect(buffer().log.slice(-1)).toEqual(["remove 0 Infinity"]);
    });

    it("does not read the old data while its remove waits", () => {
      const { element, windows, buffer, last } = playing();
      // An append runs, so the remove of the next seek waits behind it.
      last().send(media(30, 2));
      element.seek(100);
      expect(buffer().updating).toBe(true);
      element.seek(12);
      expect(windows).toHaveLength(3);
    });

    it("waits for the window of a seek when the next seek lands just after its target", () => {
      const { element, windows } = playing();
      element.seek(100);
      element.seek(104);
      expect(windows).toHaveLength(2);
      element.seek(99);
      expect(windows).toHaveLength(3);
    });

    it("asks for the gap seek at once for a target before the first keyframe of the file", () => {
      const { element, windows, events } = playing(0.08, 30);
      events.onGap.mockClear();
      element.play(20);
      element.seek(0);
      expect(windows).toHaveLength(1);
      expect(gapSeeks(events)).toEqual([0.08]);
    });

    it("waits over the gap when the data before the first keyframe was dropped", () => {
      const { element, windows, events, last, buffer } = playing(0.08, 30);
      events.onGap.mockClear();
      element.seek(150);
      element.seek(0);
      expect(windows).toHaveLength(3);
      last().send(concat(init(), media(0.08, 30)));
      buffer().drain();
      expect(gapSeeks(events)).toEqual([0.08]);
    });

    it("does not abort a source that has ended", () => {
      const { element, buffer, mediaSource } = playing();
      mediaSource.readyState = "ended";
      element.seek(100);
      buffer().drain();
      expect(buffer().aborts).toBe(0);
      expect(buffer().log.slice(-1)).toEqual(["remove 0 Infinity"]);
    });
  });

  describe("gaps in the middle of the file", () => {
    /**
     * Delivers video to 30 s, and lets the next window start at a keyframe at `next` s, as after a
     * reconnect whose new part starts in the middle of a GOP.
     */
    function skipped(
      next = 34,
      mediaOptions?: Parameters<typeof media>[2],
      options?: Parameters<typeof setup>[0],
    ) {
      const harness = playing(0, 30, options, mediaOptions);
      harness.events.onGap.mockClear();
      harness.last().end({ next: { offset: 900000, ptsMs: (next + START) * 1000 } });
      harness.buffer().drain();
      // Less than 30 s of video lies ahead, so the next window starts at once.
      harness.last().send(concat(init(), media(next, 10, mediaOptions)));
      harness.buffer().drain();
      return harness;
    }

    it("asks for the seek over a gap where the playback stops, once until the next seek", () => {
      const { element, events, windows } = skipped();
      expect(windows).toHaveLength(2);
      element.play(29.6);
      expect(events.onGap).not.toHaveBeenCalled();
      // While Chrome waits, it reports a position up to 0.3 s before the end of the range.
      element.stall(29.7);
      expect(gapSeeks(events)).toEqual([34]);
      element.fire("waiting");
      element.fire("timeupdate");
      expect(events.onGap).toHaveBeenCalledTimes(1);

      // The seek over the gap lands after it. A later stop at the same gap asks again.
      element.seek(34);
      element.play(35);
      element.seek(28);
      element.stall(29.95);
      expect(gapSeeks(events)).toEqual([34, 34]);
      expect(windows).toHaveLength(2);
    });

    it("asks nothing while the playback runs, stops before the end, or is paused", () => {
      const { element, events } = skipped();
      element.stall(29.4);
      expect(events.onGap).not.toHaveBeenCalled();
      element.play(29.9);
      expect(events.onGap).not.toHaveBeenCalled();
      element.paused = true;
      element.readyState = 2;
      element.fire("waiting");
      expect(events.onGap).not.toHaveBeenCalled();
    });

    it("asks when the range after the gap arrives after the playback stopped", () => {
      const { element, events, last, buffer } = playing(0, 30);
      events.onGap.mockClear();
      last().end({ next: { offset: 900000, ptsMs: 44000 } });
      buffer().drain();
      element.stall(29.9);
      last().send(concat(init(), media(34, 10)));
      expect(events.onGap).not.toHaveBeenCalled();
      buffer().drain();
      expect(gapSeeks(events)).toEqual([34]);
    });

    it("asks when the playback stopped and only a timeupdate comes", () => {
      const { element, events } = skipped();
      element.currentTime = 29.9;
      element.paused = false;
      element.readyState = 2;
      element.fire("timeupdate");
      expect(gapSeeks(events)).toEqual([34]);
    });

    it("asks nothing while the remove of a seek waits", () => {
      const { element, events, last, buffer } = skipped();
      // An append runs, so the remove of the next seek waits behind it.
      last().send(media(44, 2));
      element.seek(100);
      expect(buffer().updating).toBe(true);
      element.seek(32);
      expect(events.onGap).not.toHaveBeenCalled();
    });

    it("asks for the seek over a longer hole that two windows in a row prove", () => {
      const { element, events, windows } = skipped(100);
      element.stall(29.9);
      expect(gapSeeks(events)).toEqual([100]);
      element.seek(100);
      element.seeking = false;
      element.paused = true;
      element.fire("seeked");
      // A seek from after the hole goes back to the end of the range before it.
      element.seek(60);
      expect(gapSeeks(events)).toEqual([100, 29.749]);
      expect(windows).toHaveLength(2);
    });

    it("asks for the seek over a longer hole inside one window of each container", () => {
      for (const container of ["flv", "matroska"] as const) {
        const { element, events, last, buffer } = playing(0, 10, {
          source: { container },
        });
        events.onGap.mockClear();
        last().send(media(50, 10));
        buffer().drain();
        element.stall(9.9);
        expect(gapSeeks(events)).toEqual([50]);
      }
    });

    it("asks for the seek over a longer hole when the audio ends earlier and starts later", () => {
      const { element, events, buffer } = skipped(100);
      buffer().audio = [
        [0, 29.1],
        [100.9, 110],
      ];
      element.stall(29);
      expect(gapSeeks(events)).toEqual([100.9]);
    });

    it("asks nothing for a gap longer than the limit where the source has frames", () => {
      const { element, events, buffer } = playing(0, 60);
      events.onGap.mockClear();
      // The browser removed the middle, or the audio of the middle is missing.
      for (const [end, start] of [
        [30, 46],
        [28.9, 58],
      ] as const) {
        buffer().audio = [
          [0, end],
          [start, 60],
        ];
        element.stall(end - 0.1);
        element.seek(end + 0.5);
        expect(events.onGap).not.toHaveBeenCalled();
      }
    });

    it("asks nothing for a longer gap that is larger than the hole in the frames", () => {
      const { element, events, buffer } = skipped(50);
      buffer().audio = [
        [0, 28.8],
        [50, 60],
      ];
      element.stall(28.7);
      expect(events.onGap).not.toHaveBeenCalled();
      buffer().audio = [
        [0, 30],
        [51.2, 60],
      ];
      element.stall(29.9);
      expect(events.onGap).not.toHaveBeenCalled();
    });

    it("asks for the seek over a gap above the limit when only the audio makes it so long", () => {
      // The pictures end at 30 s and come back after 14.8 s. The audio comes back at 45.2 s.
      const { element, events, buffer } = skipped(44.8);
      buffer().audio = [
        [0, 30],
        [45.2, 54.8],
      ];
      element.stall(29.9);
      expect(gapSeeks(events)).toEqual([45.2]);
    });

    /** One fragment with frames at `seconds`, in the order of their decode times. */
    const reordered = (...seconds: number[]): Uint8Array => {
      const ticks = (at: number): number => Math.round((at + START) * VIDEO_TIMESCALE);
      const decodeTime = ticks(10);
      const fragments = fragment(
        {
          id: 1,
          decodeTime,
          duration: FRAME_TICKS,
          count: seconds.length,
          sync: true,
          offsets: seconds.map(
            (at, index) => ticks(at) - decodeTime - index * FRAME_TICKS,
          ),
        },
        { id: 2, decodeTime: Math.round((10 + START) * AUDIO_TIMESCALE) },
      );
      return concat(fragments, box("mdat", new Uint8Array(64)));
    };

    it("proves a hole from the latest frame, not from the last one in decode order", () => {
      const { element, events, last, buffer } = playing(0, 10);
      events.onGap.mockClear();
      last().send(concat(reordered(10, 24, 12), media(36, 10)));
      buffer().drain();
      buffer().video = [
        [0, 13],
        [36, 46],
      ];
      buffer().audio = buffer().video;
      element.stall(12.9);
      expect(events.onGap).not.toHaveBeenCalled();
    });

    it("proves no hole over a frame that comes behind a later one", () => {
      const { element, events, last, buffer } = playing(0, 10);
      events.onGap.mockClear();
      last().send(concat(reordered(10, 24, 12), media(24.8, 10)));
      buffer().drain();
      // The browser has no data for the frame at 12 s.
      buffer().video = [
        [0, 9.2],
        [24.8, 34.8],
      ];
      buffer().audio = buffer().video;
      element.stall(9.1);
      expect(events.onGap).not.toHaveBeenCalled();
    });

    it("keeps the hole on each side of a frame that comes behind a later one", () => {
      // The frames in decode order, the end of the first range, and the frame behind the hole.
      const cases: [number[], number, number][] = [
        [[10, 40.5, 40], 10, 40],
        [[10, 40, 12], 13, 40],
      ];
      for (const [frames, end, next] of cases) {
        const { element, events, last, buffer } = playing(0, 10);
        events.onGap.mockClear();
        last().send(concat(reordered(...frames), media(41, 10)));
        buffer().drain();
        buffer().video = [
          [0, end],
          [next, 51],
        ];
        buffer().audio = buffer().video;
        element.stall(end - 0.1);
        expect(gapSeeks(events)).toEqual([next]);
      }
    });

    it("drops the proofs and takes no new one when the timestamps start again", () => {
      // One hole lies in front of the restart, up to 40 s, and one behind it, up to 60 s.
      for (const next of [40, 60]) {
        const { element, events, last, buffer } = playing(0, 10);
        last().send(media(40, 8));
        buffer().drain();
        last().end({ nonMonotonic: true, next: { offset: 5000, ptsMs: START * 1000 } });
        buffer().drain();
        // The first seek drops the data, so a window of the second one reads the part behind the
        // restart.
        element.seek(100);
        element.seek(5);
        buffer().drain();
        expect(last().request.start).toEqual({
          kind: "time",
          seconds: 5 + START,
        });
        last().send(concat(init(), media(4, 6), media(60, 10)));
        buffer().drain();
        events.onGap.mockClear();
        buffer().video = [
          [0, 10],
          [next, next + 8],
        ];
        buffer().audio = buffer().video;
        element.stall(9.9);
        element.seek(30);
        expect(events.onGap).not.toHaveBeenCalled();
      }
    });

    it("takes no hole from the windows of two seeks", () => {
      const { element, events, last, buffer } = playing(0, 30);
      element.seek(100);
      buffer().drain();
      last().send(concat(init(), media(98, 10)));
      buffer().drain();
      events.onGap.mockClear();
      buffer().video = [
        [0, 30],
        [98, 108],
      ];
      buffer().audio = buffer().video;
      element.stall(29.9);
      expect(events.onGap).not.toHaveBeenCalled();
    });

    it("takes no hole over a fragment whose frames are unknown", () => {
      const { element, events, last, buffer } = playing(0, 10);
      events.onGap.mockClear();
      last().send(damagedFragment());
      buffer().drain();
      last().send(media(50, 10));
      buffer().drain();
      expect(buffer().buffered.length).toBe(2);
      element.stall(9.9);
      expect(events.onGap).not.toHaveBeenCalled();
    });

    it("starts the next window for a seek into a hole of any length", () => {
      const { element, events, windows, last, buffer } = playing(0, 30);
      events.onGap.mockClear();
      element.seek(100);
      buffer().drain();
      last().send(concat(init(), media(58, 2)));
      buffer().drain();
      // The next keyframe lies at 130 s of the media.
      last().end({ next: { offset: 900000, ptsMs: 140000 } });
      buffer().drain();
      expect(windows[2]?.request.start).toEqual({
        kind: "resume",
        offset: 900000,
        ptsMs: 140000,
      });
      last().send(concat(init(), media(130, 4)));
      buffer().drain();
      expect(gapSeeks(events)).toEqual([130]);
    });

    it("starts the next window for a seek to a place close in front of its keyframe", () => {
      const { element, events, windows, last, buffer } = playing(0, 30);
      events.onGap.mockClear();
      element.seek(129.999);
      buffer().drain();
      last().send(concat(init(), media(58, 2)));
      buffer().drain();
      last().end({ next: { offset: 900000, ptsMs: 140000 } });
      buffer().drain();
      expect(windows[2]?.request.start.kind).toBe("resume");
    });

    it("does not start the next window again when it ends at the same place", () => {
      const { element, windows, last, buffer } = playing(0, 30);
      element.seek(100);
      buffer().drain();
      // The file has no keyframe behind this place, so each window ends there.
      const end = { next: { offset: 900000, ptsMs: 140000 } };
      last().send(concat(init(), media(58, 2)));
      buffer().drain();
      last().end(end);
      buffer().drain();
      expect(windows).toHaveLength(3);
      last().send(concat(init(), media(58, 2)));
      buffer().drain();
      last().end(end);
      buffer().drain();
      element.fire("timeupdate");
      expect(windows).toHaveLength(3);
      // The next seek starts at its own target.
      element.seek(20);
      expect(windows).toHaveLength(4);
      expect(windows[3]?.request.start).toEqual({ kind: "time", seconds: 20 + START });
    });

    it("asks for the seek over the gap at once for a seek into it, and keeps the data", () => {
      const { element, events, windows, buffer } = skipped();
      element.seek(32);
      expect(gapSeeks(events)).toEqual([34]);
      expect(windows).toHaveLength(2);
      expect(buffer().log).not.toContain("remove 0 Infinity");
    });

    it("asks for the seek over the gap for a seek into the end of the range before it", () => {
      const { element, events } = skipped();
      // Chrome completes no seek with less than 200 ms of data after its target.
      element.seek(29.7);
      expect(events.onGap).not.toHaveBeenCalled();
      element.seek(29.8);
      expect(gapSeeks(events)).toEqual([34]);
    });

    it("seeks back before the gap for a seek that came from after it", () => {
      const { element, events } = skipped();
      element.seek(36);
      element.seeking = false;
      element.fire("seeked");
      // A frame step back from the first frame after the gap lands in the hole.
      element.seek(33.98);
      expect(gapSeeks(events)).toEqual([29.749]);
      // The seek back lands where a seek completes.
      element.seek(29.749);
      expect(events.onGap).toHaveBeenCalledTimes(1);
      element.seeking = false;
      element.fire("seeked");

      // A click from after the gap into the end of the range goes there too.
      element.seek(40);
      element.seeking = false;
      element.fire("seeked");
      element.seek(29.9);
      expect(gapSeeks(events)).toEqual([29.749, 29.749]);
      // The playback always goes on after the gap.
      element.seek(29.749);
      element.seeking = false;
      element.fire("seeked");
      element.stall(29.95);
      expect(gapSeeks(events)).toEqual([29.749, 29.749, 34]);
    });

    it("goes on after the gap for a seek from after it during the playback", () => {
      const { element, events } = skipped();
      element.play(36);
      // The seek to the In of a segment playback, which plays at once.
      element.seek(32);
      expect(gapSeeks(events)).toEqual([34]);
    });

    it("lets WebKit complete a seek into the end of the range before a hole", () => {
      const { element, events } = skipped(34, undefined, { seekTail: 0 });
      element.seek(29.95);
      expect(events.onGap).not.toHaveBeenCalled();
      element.seek(30.5);
      expect(gapSeeks(events)).toEqual([34]);
      // A seek from after the hole goes back to the end of the range before it.
      element.seek(36);
      element.seeking = false;
      element.fire("seeked");
      element.seek(33.98);
      expect(gapSeeks(events)).toEqual([34, 29.999]);
    });

    it("reads the hole from the buffered ranges, which end where the audio ends", () => {
      // The audio ends 0.5 s before the video, so the video holds the target, but the element
      // cannot play there.
      const { element, events, windows } = skipped(34, { audioLag: -0.5 });
      element.seek(29.8);
      expect(gapSeeks(events)).toEqual([34]);
      expect(windows).toHaveLength(2);
    });

    it("goes on with the next window when the window of a seek stops before its target", () => {
      const { element, windows, last, buffer, events } = playing(0, 30);
      events.onGap.mockClear();
      element.seek(100);
      expect(windows).toHaveLength(2);
      buffer().drain();
      // The window starts at the keyframe before the target, and it stops at a new decoder
      // configuration before the target. The next window starts at the keyframe after the
      // stretch that it skips.
      last().send(concat(init(), media(96, 3)));
      buffer().drain();
      last().end({ next: { offset: 900000, ptsMs: 112000 } });
      buffer().drain();
      expect(windows).toHaveLength(3);
      expect(windows[2]?.request.start).toEqual({
        kind: "resume",
        offset: 900000,
        ptsMs: 112000,
      });
      expect(events.onGap).not.toHaveBeenCalled();
      last().send(concat(init(), media(102, 4)));
      buffer().drain();
      expect(gapSeeks(events)).toEqual([102]);
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
    });

    it("ignores the hole that a window by time leaves while it rewrites the data", () => {
      const { buffer, last, element, events, windows } = playing(0, 64, {
        source: { container: "matroska" },
      });
      events.onGap.mockClear();
      last().end();
      buffer().drain();
      element.play(40);
      expect(windows).toHaveLength(2);
      // The window starts by time before the end of the data, and its first fragment replaces
      // old frames. The browser drops the old frames up to the next old keyframe, so `buffered`
      // has a hole until the window fills it. A window shows that only when it holds back too
      // many bytes for one append.
      last().send(concat(init(), media(58, 0.5), filler(MAX_JOINED_BYTES)));
      buffer().drain();
      buffer().video = [
        [0, 58.5],
        [60, 64],
      ];
      buffer().audio = [
        [0, 58.5],
        [60, 64],
      ];
      element.stall(58.4);
      element.seek(59);
      expect(events.onGap).not.toHaveBeenCalled();
      expect(windows).toHaveLength(2);
      last().send(media(58.5, 2));
      buffer().drain();
      expect(buffer().buffered.length).toBe(1);
      expect(events.onGap).not.toHaveBeenCalled();

      // A hole that stays after the window appended past it is permanent.
      buffer().video = [
        [0, 58.5],
        [60, 64],
      ];
      buffer().audio = [
        [0, 58.5],
        [60, 64],
      ];
      element.stall(58.4);
      expect(gapSeeks(events)).toEqual([60]);
    });

    it("counts a hole before the first frame of a window by time", () => {
      const { buffer, last, element, events } = playing(0, 64, {
        source: { container: "matroska" },
      });
      events.onGap.mockClear();
      last().end();
      buffer().drain();
      element.play(40);
      // The first fragment of the window is known. The window holds it back.
      last().send(concat(init(), media(58, 0.5)));
      buffer().video = [
        [0, 50],
        [53, 58.5],
      ];
      buffer().audio = [
        [0, 50],
        [53, 58.5],
      ];
      element.stall(49.9);
      expect(gapSeeks(events)).toEqual([53]);
    });

    it("starts no window for a target far after the video of its window", () => {
      const { element, windows, last, buffer, events } = playing(0, 30);
      events.onGap.mockClear();
      element.seek(100);
      buffer().drain();
      last().send(concat(init(), media(80, 4)));
      buffer().drain();
      last().end({ next: { offset: 900000, ptsMs: 95000 } });
      buffer().drain();
      expect(windows).toHaveLength(2);
      expect(events.onGap).not.toHaveBeenCalled();
    });
  });

  describe("the following windows", () => {
    it("prefetches when less than 30 s of video lies ahead, also with late audio", () => {
      const { buffer, last, windows, element } = playing(0, 60, undefined, {
        audioLag: 0.02,
      });
      last().end({ next: { offset: 900000, ptsMs: 70000 } });
      buffer().drain();
      expect(windows).toHaveLength(1);
      element.play(29);
      buffer().drain();
      expect(windows).toHaveLength(1);
      element.play(31);
      expect(windows[1]?.request.start).toEqual({
        kind: "resume",
        offset: 900000,
        ptsMs: 70000,
      });
    });

    it("goes on by time when the window ended without a resume point, and never in a loop", () => {
      const { buffer, last, windows, element, events } = playing(0, 60);
      last().end({ next: null });
      buffer().drain();
      element.play(40);
      const start = windows[1]?.request.start;
      expect(start?.kind === "time" ? start.seconds : 0).toBeCloseTo(68, 6);

      // The next window delivers the same last fragment again, so the chain stops and the
      // preview hears of it.
      last().send(concat(init(), media(58, 2)));
      buffer().drain();
      last().end({ next: null });
      buffer().drain();
      element.play(50);
      expect(windows).toHaveLength(2);
      // The video up to the place where the windows end still plays.
      expect(events.onFailure).not.toHaveBeenCalled();
      element.play(60);
      expect(events.onFailure).toHaveBeenCalledWith(
        expect.objectContaining({ kind: "windowFailed", code: "noProgress" }),
      );
    });

    it("fails where the playback stops when the audio ends before the video", () => {
      // The buffered range is the intersection of the tracks, so it ends 0.5 s before the
      // video, and the element stops there.
      const lead = { audioLag: -0.5 };
      const { buffer, last, element, events } = playing(0, 60, undefined, lead);
      last().end({ next: null });
      buffer().drain();
      element.play(40);
      last().send(concat(init(), media(58, 2, lead)));
      buffer().drain();
      last().end({ next: null });
      buffer().drain();
      element.play(59.2);
      expect(events.onFailure).not.toHaveBeenCalled();
      // A remove behind the position runs, and the range can still grow while operations wait.
      element.play(59.3);
      expect(events.onFailure).not.toHaveBeenCalled();
      // The queue checks again when it is empty.
      buffer().drain();
      expect(events.onFailure).toHaveBeenCalledWith(
        expect.objectContaining({ kind: "windowFailed", code: "noProgress" }),
      );
    });

    it("ends the stream after the last window, and again after each change", () => {
      const { mediaSource, buffer, last, element, windows } = playing(0, 50);
      last().end({ reachedEnd: true });
      buffer().drain();
      expect(mediaSource.ends).toBe(1);
      expect(mediaSource.readyState).toBe("ended");

      // A remove behind the position sets the source open again.
      element.play(45);
      expect(buffer().removed[buffer().removed.length - 1]).toEqual([0, 24]);
      expect(mediaSource.readyState).toBe("open");
      buffer().finish();
      expect(mediaSource.ends).toBe(2);
      expect(windows).toHaveLength(1);
    });

    it("tries the end of the stream once per change", () => {
      const { mediaSource, buffer, last } = playing(0, 50);
      mediaSource.endOfStream = () => {
        mediaSource.ends++;
        throw new DOMException("busy", "InvalidStateError");
      };
      last().end({ reachedEnd: true });
      buffer().drain();
      expect(mediaSource.ends).toBe(1);
    });

    it("removes the data more than 20 s behind the position up to a keyframe", () => {
      const { buffer, element } = playing(0, 80, undefined, { gop: 10 });
      element.play(55);
      expect(buffer().removed).toEqual([[0, 30]]);
    });

    it("keeps the GOP that holds the position when the SourceBuffer is full", () => {
      const { buffer, last, element } = playing(0, 30, undefined, { gop: 4 });
      element.play(15);
      buffer().quotaErrors = 1;
      last().send(media(30, 2));
      // The keyframe at or before 13 s is the one at 12 s.
      expect(buffer().removed).toEqual([[0, 12]]);
      buffer().drain();
      expect(buffer().video[buffer().video.length - 1]?.[1]).toBeCloseTo(32, 6);
    });

    it("makes room when the position moves past a keyframe", () => {
      const { buffer, last, element } = playing(0, 30, undefined, { gop: 10 });
      element.play(5);
      buffer().quotaErrors = 1;
      last().send(media(30, 2, { gop: 10 }));
      expect(buffer().removed).toEqual([]);
      element.play(15);
      expect(buffer().removed).toEqual([[0, 10]]);
      buffer().drain();
      expect(buffer().video[buffer().video.length - 1]?.[1]).toBeCloseTo(32, 6);
    });

    it("makes room from the target of a seek", () => {
      const { buffer, last, element } = playing(0, 30, undefined, { gop: 10 });
      element.play(5);
      buffer().quotaErrors = 1;
      last().send(media(30, 2, { gop: 10 }));
      element.seek(25);
      expect(buffer().removed).toEqual([[0, 20]]);
    });

    it("starts a window at a seek target whose data waits for room", () => {
      const { buffer, last, element, windows } = playing(0, 30, undefined, { gop: 30 });
      element.play(10);
      buffer().quotaErrors = 1;
      last().send(media(30, 2, { gop: 30 }));
      element.seek(31);
      expect(windows).toHaveLength(2);
      expect(buffer().log).toContain("remove 0 Infinity");
    });

    it("drops the data 30 s behind the position when it knows no keyframe", () => {
      const { buffer, last, element } = playing(0, 60, undefined, { keyframes: false });
      element.play(45);
      buffer().quotaErrors = 1;
      last().send(media(60, 2, { keyframes: false }));
      expect(buffer().removed).toEqual([[0, 15]]);
    });

    it("forgets the video up to the keyframe where the browser removed it", () => {
      const { buffer, last, element, windows } = playing(0, 30);
      element.play(25);
      // The browser removed the GOPs up to the keyframe at 12 s.
      buffer().video = buffer().video.map(([, end]) => [12, end]);
      buffer().audio = buffer().audio.map(([, end]) => [12, end]);
      last().send(media(30, 2));
      buffer().drain();
      element.seek(11.5);
      expect(windows).toHaveLength(2);
    });

    it("keeps at most 1 s before a range when it knows no keyframe", () => {
      const { buffer, last, element, windows } = playing(0, 30, undefined, {
        keyframes: false,
      });
      element.play(25);
      // The browser removed the data up to a keyframe that the fragments do not mark.
      buffer().video = buffer().video.map(([, end]) => [12.3, end]);
      buffer().audio = buffer().audio.map(([, end]) => [12.3, end]);
      last().send(media(30, 2, { keyframes: false }));
      buffer().drain();
      element.seek(11);
      expect(windows).toHaveLength(2);
    });

    it("counts the span of a moof only when its mdat is appended", () => {
      const { mediaSource, buffer, last, events } = setup();
      mediaSource.open();
      const moof = fragment(
        {
          id: 1,
          decodeTime: Math.round(10.08 * VIDEO_TIMESCALE),
          duration: FRAME_TICKS,
          count: 50,
        },
        {
          id: 2,
          decodeTime: Math.round(10.08 * AUDIO_TIMESCALE),
          duration: AAC_TICKS,
          count: 94,
        },
      );
      last().send(concat(init(), moof));
      buffer().drain();
      expect(events.onGap).not.toHaveBeenCalled();
      last().send(box("mdat", new Uint8Array(64)));
      buffer().drain();
      expect(gapSeeks(events)).toEqual([0.08]);
    });

    it("drops the fragment of a window that a seek stopped between its moof and its mdat", () => {
      const { last, element, windows, buffer } = playing(0, 30);
      const old = last();
      old.send(
        fragment({
          id: 1,
          decodeTime: Math.round(40 * VIDEO_TIMESCALE),
          duration: FRAME_TICKS,
          count: 50,
        }),
      );
      element.seek(100);
      old.listener.onChunk(new Uint8Array(box("mdat", new Uint8Array(64))));
      buffer().drain();
      element.seek(41);
      expect(windows).toHaveLength(3);
    });

    it("forgets the data that the browser removed on its own", () => {
      const { buffer, last, element, windows } = playing(0, 30);
      element.play(25);
      // Chromium frees the data behind the position during an append.
      buffer().video = buffer().video.map(([, end]) => [12, end]);
      buffer().audio = buffer().audio.map(([, end]) => [12, end]);
      last().send(media(30, 2));
      buffer().drain();
      element.seek(5);
      expect(windows).toHaveLength(2);
      expect(windows[1]?.request.start).toEqual({ kind: "time", seconds: 15 });
    });

    it("knows the start of each appended frame and forgets the frames that go", () => {
      const { buffer, element, controller } = playing(0, 80, undefined, { gop: 10 });
      const starts = controller.frameStarts();
      expect(starts).toHaveLength(80 * 25);
      expect(starts[0]).toBeCloseTo(0, 9);
      expect(starts[1]).toBeCloseTo(0.04, 9);
      expect(starts[starts.length - 1]).toBeCloseTo(79.96, 9);
      // A remove behind the position drops the frames before the keyframe at 30 s.
      element.play(55);
      expect(buffer().removed).toEqual([[0, 30]]);
      expect(controller.frameStarts()[0]).toBeCloseTo(30, 9);
      // A seek that drops the data drops every frame.
      element.seek(150);
      expect(controller.frameStarts()).toEqual([]);
    });

    describe("a fragment that ends in front of the B frames of its last P frame", () => {
      /** 40 s of video, then two fragments of groups P B B B that cut a group. */
      function cutGroup(source?: Partial<MseSource>) {
        const harness = playing(0, 40, { source }, { gop: 10 });
        const shown = [
          1000, 1004, 1002, 1001, 1003, 1008, 1006, 1005, 1007, 1012, 1010,
        ];
        harness.last().send(pictures(998, shown, true));
        harness.buffer().drain();
        // 1009 is not there yet, so a step must not go from 1008 to 1010.
        expect(picturesFrom(harness.controller, 1000)).toEqual([
          1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008,
        ]);
        return harness;
      }

      it("gives the P frame once the frames in front of it are there", () => {
        const { last, buffer, controller } = cutGroup();
        last().send(pictures(1009, [1009, 1011]));
        buffer().drain();
        expect(picturesFrom(controller, 1007)).toEqual([1007, 1008, 1009, 1010, 1011]);
        last().send(pictures(1011, [1016, 1014, 1013]));
        buffer().drain();
        expect(picturesFrom(controller, 1010)).toEqual([1010, 1011, 1012, 1013, 1014]);
      });

      it.each([
        ["the file", { reachedEnd: true }],
        ["an FLV window in front of a keyframe", { next: { offset: 9, ptsMs: 50520 } }],
      ])("gives the last frames at the end of %s", (_name, end) => {
        const { last, buffer, controller, element } = cutGroup();
        last().send(pictures(1009, [1009, 1011]));
        last().end(end);
        buffer().drain();
        expect(picturesFrom(controller, 1009)).toEqual([1009, 1010, 1011, 1012]);
        // The span of the last fragment counts its two frames from 1009, so it ends in front of
        // 1012. A remove behind the position compares the frames with the spans.
        element.play(39);
        expect(buffer().removed).toEqual([[0, 10]]);
        buffer().drain();
        expect(picturesFrom(controller, 1009)).toEqual([1009, 1010, 1011, 1012]);
      });

      it("waits for the next window at the end of a window by time", () => {
        // Such a window ends in decode order, so the frames in front of its last P frame can be
        // missing. The next window writes that part again.
        const { last, buffer, controller, element, windows } = cutGroup({
          container: "matroska",
          pcm: false,
        });
        last().end();
        buffer().drain();
        expect(picturesFrom(controller, 1007)).toEqual([1007, 1008]);
        element.play(15);
        expect(windows).toHaveLength(2);
        const shown = [1000, 1004, 1002, 1001, 1003, 1008, 1006, 1005, 1007, 1012];
        last().send(concat(init(), pictures(998, shown, true)));
        last().send(pictures(1008, [1010, 1009, 1011]));
        last().send(pictures(1011, [1016, 1014, 1013, 1015, 1020, 1018, 1017, 1019]));
        buffer().drain();
        expect(picturesFrom(controller, 1007)).toEqual([
          1007, 1008, 1009, 1010, 1011, 1012, 1013, 1014, 1015, 1016, 1017, 1018, 1019,
        ]);
      });

      it.each([
        ["", false],
        [" during an append", true],
      ])("forgets the frames that wait when a seek drops the data%s", (_name, runs) => {
        const { last, buffer, controller, element, windows } = cutGroup();
        element.play(38);
        buffer().drain();
        if (runs) {
          last().send(pictures(1009, [1009, 1011, 1016]));
        }
        element.seek(5);
        last().send(concat(init(), media(4, 2)));
        last().end({ next: { offset: 9, ptsMs: 16000 } });
        buffer().drain();
        expect(controller.frameStarts()).toHaveLength(50);
        expect(picturesFrom(controller, 1000)).toEqual([]);
        // The data of these frames is gone, so a seek to one of them asks for a window there.
        element.seek(1016 / 25);
        expect(windows[windows.length - 1].request.start).toEqual({
          kind: "time",
          seconds: START + 1016 / 25,
        });
      });
    });

    it("gives no frames once a fragment states no frame times, until a seek drops the data", () => {
      const { buffer, element, controller, last } = playing(0, 4);
      expect(controller.frameStarts()).toHaveLength(100);
      // A fragment of 25 frames with no sample duration.
      last().send(
        concat(
          fragment({
            id: 1,
            decodeTime: Math.round((4 + START) * VIDEO_TIMESCALE),
            duration: 0,
            count: 25,
            sync: true,
          }),
          box("mdat", new Uint8Array(64)),
        ),
      );
      buffer().drain();
      expect(controller.frameStarts()).toEqual([]);

      element.seek(100);
      buffer().drain();
      last().send(concat(init(), media(100, 2)));
      buffer().drain();
      expect(controller.frameStarts()).toHaveLength(50);
    });

    describe("the last frame of the file", () => {
      /** Pictures 1000 to 1004. The last one in decode order is 1003. */
      const END_PICTURES = pictures(998, [1000, 1004, 1002, 1001, 1003], true);

      it("is known from the end of the last window until a seek drops the data", () => {
        const { last, buffer, controller, element, windows } = playing(
          0,
          40,
          {},
          { gop: 10 },
        );
        last().send(END_PICTURES);
        last().end({ reachedEnd: true });
        // The append of the last pictures still runs.
        expect(controller.lastFrameStart()).toBeNull();
        buffer().drain();
        expect(controller.lastFrameStart()).toBeCloseTo(1004 / 25, 9);
        // A remove behind the position and a seek into the data keep it.
        element.play(39);
        buffer().drain();
        expect(buffer().removed).toEqual([[0, 10]]);
        element.seek(39.9);
        expect(controller.lastFrameStart()).toBeCloseTo(1004 / 25, 9);

        element.seek(5);
        expect(windows).toHaveLength(2);
        expect(controller.lastFrameStart()).toBeNull();
        last().send(concat(init(), media(0, 40, { gop: 10 }), END_PICTURES));
        buffer().drain();
        expect(controller.lastFrameStart()).toBeNull();
        last().end({ reachedEnd: true });
        buffer().drain();
        expect(controller.lastFrameStart()).toBeCloseTo(1004 / 25, 9);
      });

      it("is known when the audio ends 10 s before the video, where the frame list ends early", () => {
        const { last, buffer, controller } = playing(0, 40);
        last().send(media(40, 10, { audio: false }));
        last().end({ reachedEnd: true });
        buffer().drain();
        const starts = controller.frameStarts();
        expect(starts[starts.length - 1]).toBeLessThan(42);
        expect(controller.lastFrameStart()).toBeCloseTo(49.96, 9);
      });

      it.each([
        ["in front of a keyframe", { next: { offset: 9, ptsMs: 40200 } }],
        ["with no report of its writer", {}],
      ])("is not known at the end of an FLV window %s", (_name, end) => {
        const { last, buffer, controller } = playing(0, 40);
        last().send(END_PICTURES);
        last().end(end);
        buffer().drain();
        expect(controller.lastFrameStart()).toBeNull();
      });

      it.each([
        ["a fragment did not parse", damagedFragment(), {}],
        ["the timestamps decrease", new Uint8Array(), { nonMonotonic: true }],
      ])("is not known when %s", (_name, damage, end) => {
        const { last, buffer, controller, element, windows } = playing(0, 30);
        last().send(damage);
        last().end({ next: { offset: 9, ptsMs: 40000 }, ...end });
        buffer().drain();
        element.play(15);
        expect(windows).toHaveLength(2);
        last().send(concat(init(), media(30, 2)));
        last().end({ reachedEnd: true });
        buffer().drain();
        expect(controller.lastFrameStart()).toBeNull();
      });
    });

    it("forgets the frames of the data that the browser removed on its own", () => {
      const { buffer, last, element, controller } = playing(0, 30);
      element.play(25);
      buffer().video = buffer().video.map(([, end]) => [12, end]);
      buffer().audio = buffer().audio.map(([, end]) => [12, end]);
      last().send(media(30, 2));
      buffer().drain();
      const starts = controller.frameStarts();
      expect(starts[0]).toBeCloseTo(12, 9);
      expect(starts[starts.length - 1]).toBeCloseTo(31.96, 9);
    });

    it("waits for the position when no keyframe lies behind it", () => {
      // One GOP of 30 s: no remove can keep the frame on screen.
      const { buffer, last, element } = playing(0, 30, undefined, { gop: 30 });
      element.play(10);
      buffer().quotaErrors = 1;
      const count = buffer().appended.length;
      last().send(media(30, 2, { gop: 30 }));
      expect(buffer().appended).toHaveLength(count);
      expect(buffer().removed).toEqual([]);
    });
  });

  describe("the data that a window by time writes again", () => {
    /** Delivers 64 s of video, and starts the next window, which goes on by time from there. */
    function rewriting(options?: Parameters<typeof setup>[0]) {
      const harness = playing(0, 64, { source: { container: "matroska" }, ...options });
      harness.last().end();
      harness.buffer().drain();
      harness.element.play(40);
      harness.buffer().drain();
      expect(harness.windows).toHaveLength(2);
      const before = harness.buffer().appended.length;
      return {
        ...harness,
        /** The sizes of the appends of the next window. */
        appends: () => {
          harness.buffer().drain();
          return harness.buffer().appended.slice(before);
        },
      };
    }

    it("goes into the SourceBuffer in one append, up to a little after the old data", () => {
      const { buffer, last, appends } = rewriting();
      const behind = media(64.2, 2);
      const pieces = [
        init(),
        media(58, 4),
        media(62, 2),
        media(64, 0.2),
        // The `moof` states an end after the old data, and its frames are not all here yet.
        behind.subarray(0, -10),
      ];
      for (const piece of pieces) {
        last().send(piece);
        expect(appends()).toEqual([]);
      }
      // Rust sends nothing more while 8 MiB have no acknowledgement.
      expect(last().acks).toEqual(pieces.map((piece) => piece.byteLength));

      last().send(behind.subarray(-10));
      const size = pieces.reduce((sum, piece) => sum + piece.byteLength, 10);
      expect(appends()).toEqual([size]);
      expect(last().acks).toEqual([...pieces.map((piece) => piece.byteLength), 10]);
      expect(buffer().errors).toBe(0);
      expect(buffer().video).toEqual([[20, 66.2]]);

      // The data after it goes in as it comes.
      const next = [media(66.2, 1), media(67.2, 1).subarray(0, 100)];
      next.forEach((piece) => last().send(piece));
      expect(appends()).toEqual([size, ...next.map((piece) => piece.byteLength)]);
      expect(last().acks.slice(-2)).toEqual(next.map((piece) => piece.byteLength));
      last().end();
      expect(appends()).toHaveLength(3);
    });

    it("goes in at the end of a window that ends before that", async () => {
      const { mediaSource, buffer, last, controller, appends } = rewriting({
        source: { container: "matroska", durationSeconds: 64.2 },
      });
      await last().open({ seekSeconds: 69 });
      const piece = concat(init(), media(58, 6.2));
      last().send(piece);
      expect(appends()).toEqual([]);
      last().end();
      expect(appends()).toEqual([piece.byteLength]);
      expect(buffer().video).toEqual([[20, 64.2]]);
      expect(controller.frameStarts()).toHaveLength(44.2 * 25);
      expect(mediaSource.ends).toBe(1);
    });

    it("goes in with one append and then piece by piece when it is large", () => {
      const { buffer, last, appends } = rewriting();
      const large = concat(init(), media(58, 2), filler(MAX_JOINED_BYTES));
      last().send(large);
      expect(appends()).toEqual([large.byteLength]);
      // The window holds nothing back any more, so an acknowledgement waits for its append.
      const rest = [media(60, 1), media(61, 1)];
      rest.forEach((piece) => last().send(piece));
      expect(last().acks).toEqual([large.byteLength]);
      buffer().finish();
      expect(last().acks).toEqual([large.byteLength, rest[0].byteLength]);
      expect(appends()).toEqual([large, ...rest].map((piece) => piece.byteLength));
    });

    it("goes in piece by piece when the SourceBuffer has no room for one append", () => {
      const { buffer, last, controller, element, appends } = rewriting();
      const pieces = [concat(init(), media(58, 2)), media(60, 2), media(62, 4)];
      // The first try removes the data behind the position. The second one finds nothing more.
      buffer().quotaErrors = 2;
      pieces.forEach((piece) => last().send(piece));
      const sizes = pieces.map((piece) => piece.byteLength);
      expect(buffer().appended.slice(-1)).not.toEqual(sizes.slice(0, 1));
      buffer().finish();
      expect(buffer().removed.slice(-1)).toEqual([[0, 38]]);
      expect(buffer().appended.slice(-1)).toEqual(sizes.slice(0, 1));

      // The room goes again, and the next piece waits until the position moves.
      buffer().quotaErrors = 1;
      expect(appends()).toEqual(sizes.slice(0, 1));
      element.play(42.5);
      expect(appends()).toEqual(sizes);
      expect(last().acks).toEqual(sizes);
      expect(buffer().errors).toBe(0);
      expect(buffer().video).toEqual([[40, 66]]);
      expect(controller.frameStarts()).toHaveLength(26 * 25);
    });

    it("stays one append when a remove makes the room", () => {
      const { buffer, last, appends } = rewriting();
      buffer().quotaErrors = 1;
      const pieces = [concat(init(), media(58, 2)), media(60, 6)];
      pieces.forEach((piece) => last().send(piece));
      expect(appends()).toEqual([pieces[0].byteLength + pieces[1].byteLength]);
      expect(buffer().removed.slice(-1)).toEqual([[0, 38]]);
    });

    it.each(["failed", "canceled"] as const)(
      "does not go in when the window ends as %s",
      (status) => {
        const { buffer, last, appends } = rewriting();
        last().send(concat(init(), media(58, 2)));
        last().end({ status });
        expect(appends()).toEqual([]);
        expect(buffer().video).toEqual([[20, 64]]);
      },
    );

    it("reports a running seek whose data that append wrote again", () => {
      const { buffer, last, element, events } = rewriting();
      last().send(concat(init(), media(58, 8)));
      element.seek(61);
      buffer().finish();
      expect(events.onSeekDataArrived.mock.calls).toEqual([[61, true]]);

      // An append that replaces no data leaves a seek alone.
      element.seek(62);
      last().send(media(66, 2));
      buffer().drain();
      expect(events.onSeekDataArrived).toHaveBeenCalledTimes(1);
    });

    it.each([
      ["began and ended", false],
      ["ended", true],
    ])("reports a seek that %s while that append ran", (_name, before) => {
      const { buffer, last, element, events } = rewriting();
      const bytes = concat(init(), media(58, 8));
      if (before) {
        element.seek(61);
        last().send(bytes);
      } else {
        last().send(bytes);
        element.seek(61);
      }
      element.seeking = false;
      element.fire("seeked");
      buffer().finish();
      expect(events.onSeekDataArrived.mock.calls).toEqual([[61, true]]);
    });

    it("reports a seek whose event comes after the end of that append", () => {
      const { buffer, last, element, events } = rewriting();
      last().send(concat(init(), media(58, 8)));
      element.currentTime = 61;
      element.seeking = true;
      buffer().finish();
      element.fire("seeking");
      expect(events.onSeekDataArrived.mock.calls).toEqual([[61, true]]);
    });

    it.each([
      ["far in front of the part that the append wrote", 57.5, false],
      ["between the edges of two of its fragments", 60.1, true],
      ["a little in front of it, as in an open group", 57.9, true],
    ])("tells a running seek %s from the others", (_name, target, reported) => {
      const { buffer, last, element, events } = rewriting();
      last().send(concat(init(), media(58, 2), media(60.2, 5.8)));
      element.seek(target);
      buffer().finish();
      expect(events.onSeekDataArrived).toHaveBeenCalledTimes(reported ? 1 : 0);
    });

    it("reports no running seek behind the first append of a large part", () => {
      const { buffer, last, element, events } = rewriting();
      last().send(concat(init(), media(58, 2), filler(MAX_JOINED_BYTES)));
      // The old data at 62 s is not written again yet, and the browser can have dropped it.
      element.seek(62);
      buffer().finish();
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
    });

    it("reports nothing while no seek runs", () => {
      const { buffer, last, element, events } = rewriting();
      element.seek(61);
      element.seeking = false;
      element.fire("seeked");
      last().send(concat(init(), media(58, 8)));
      buffer().finish();
      expect(events.onSeekDataArrived).not.toHaveBeenCalled();
    });

    it("reports a seek once when its own window brings the data", () => {
      const { buffer, last, element, events } = rewriting();
      element.seek(100.9);
      last().send(concat(init(), media(97, 4)));
      buffer().drain();
      last().send(media(101, 2));
      buffer().drain();
      expect(events.onSeekDataArrived.mock.calls).toEqual([[100.9, true]]);
    });

    it("holds back no piece of a window that writes no data again", () => {
      const header = init();
      // A window at the target of a seek, and an FLV window that starts where the last one ended.
      const seek = playing(0, 30, { source: { container: "matroska" } });
      seek.element.seek(100);
      const flv = playing(0, 60);
      flv.last().end({ next: { offset: 900000, ptsMs: 70000 } });
      flv.buffer().drain();
      flv.element.play(40);
      for (const { windows, last, buffer } of [seek, flv]) {
        expect(windows).toHaveLength(2);
        last().send(header);
        buffer().drain();
        expect(buffer().appended.slice(-1)).toEqual([header.byteLength]);
      }
    });
  });

  describe("MPEG-TS and Matroska", () => {
    const tsSource = {
      container: "mpegTs" as const,
      formatStartTime: { n: 9, d: 1 },
      pcm: false,
    };

    it("names the video stream of an MP4, and of no other source", () => {
      const requests = (source: Partial<MseSource>) => {
        const { windows, element } = playing(0, 30, {
          source: { ...tsSource, ...source },
        });
        element.seek(100);
        return windows.map((window) => window.request);
      };
      for (const request of requests({ container: "mp4" })) {
        expect(request).toMatchObject({ container: "mp4", videoStreamIndex: 2 });
      }
      for (const request of requests({})) {
        expect(request).not.toHaveProperty("videoStreamIndex");
      }
    });

    it("knows each frame of a window that starts with decode times below 0", () => {
      const { mediaSource, last, buffer, controller, events } = setup({
        source: {
          container: "matroska",
          formatStartTime: { n: -23, d: 1000 },
          videoStartSeconds: 0,
          pcm: false,
        },
      });
      mediaSource.open();
      // Two groups I P B B, whose first pictures show two frames after their decode time.
      const group = (frame: number, sync: boolean) =>
        fragment(
          {
            id: 1,
            decodeTime: (frame - 2) * FRAME_TICKS,
            duration: FRAME_TICKS,
            count: 4,
            sync,
            offsets: [2, 4, 1, 1].map((frames) => frames * FRAME_TICKS),
          },
          {
            id: 2,
            decodeTime: Math.round((frame / 25) * AUDIO_TIMESCALE) - AAC_TICKS,
            duration: AAC_TICKS,
            count: 9,
          },
        );
      const mdat = box("mdat", new Uint8Array(64));
      last().send(concat(init(), group(0, true), mdat, group(4, false), mdat));
      buffer().drain();
      expect(events.onExpectedFirstFrame.mock.calls).toEqual([[0]]);
      // Picture 7 waits: the next fragment could hold a picture in front of it.
      expect(controller.frameStarts().map((time) => Math.round(time * 25))).toEqual([
        0, 1, 2, 3, 4, 5, 6,
      ]);
    });

    it("names the audio stream of the source by its absolute index", () => {
      // The preferred stream of the file is its second audio stream (ADR 070).
      const { windows, element } = playing(0, 30, {
        source: { ...tsSource, audioStreamIndex: 3 },
      });
      element.seek(100);
      expect(windows.map((window) => window.request.audioStreamIndex)).toEqual([3, 3]);
    });

    it("sends no audio stream for an FLV or a source with no audio", () => {
      const flv = playing(0, 30);
      expect(flv.windows[0]?.request).not.toHaveProperty("audioStreamIndex");
      const silent = playing(0, 30, {
        source: {
          ...tsSource,
          audio: "omit",
          audioCodec: null,
          audioStreamIndex: null,
        },
      });
      expect(silent.windows[0]?.request).not.toHaveProperty("audioStreamIndex");
    });

    it("doubles the margin when the window starts after its target", async () => {
      const { last, windows, element } = playing(0, 30, { source: tsSource });
      element.seek(100);
      expect(windows[1]?.request).toMatchObject({
        container: "mpegTs",
        start: { kind: "time", seconds: 110 },
        formatStartTime: { n: 9, d: 1 },
        pcm: false,
      });
      expect(windows[1]?.request.marginSeconds).toBeUndefined();
      await last().open({ seekSeconds: 96 });
      last().send(concat(init(), media(100.5, 2)));
      expect(windows).toHaveLength(3);
      expect(windows[2]?.request.marginSeconds).toBe(10);
    });

    it("waits over the gap when the input seek reads from the file start", () => {
      const { windows, element, events, last, buffer } = playing(0.5, 30, {
        source: tsSource,
      });
      expect(gapSeeks(events)).toEqual([0.5]);
      element.seek(150);
      element.seek(0.3);
      last().send(concat(init(), media(0.5, 30)));
      buffer().drain();
      expect(windows).toHaveLength(3);
      expect(events.onGap).toHaveBeenCalledTimes(2);
    });

    it("keeps the data when the next window starts after its target, and resets the parser", () => {
      const { buffer, last, windows, element } = playing(0, 64, {
        source: { container: "matroska" },
      });
      last().end();
      buffer().drain();
      element.play(40);
      expect(windows[1]?.request.start).toEqual({ kind: "time", seconds: 74 });
      // The init and the first half of the moof arrive before the rest of the moof.
      const late = concat(init(), media(66, 2));
      last().send(late.subarray(0, init().byteLength + 40));
      buffer().drain();
      last().send(late.subarray(init().byteLength + 40));
      expect(windows).toHaveLength(3);
      expect(windows[2]?.request).toMatchObject({
        start: { kind: "time", seconds: 74 },
        marginSeconds: 10,
      });
      expect(windows[1]?.closed).toBe(true);
      expect(buffer().log.slice(-1)).toEqual(["abort"]);
      last().send(concat(init(), media(62, 4)));
      buffer().drain();
      expect(buffer().errors).toBe(0);
      expect(buffer().log).not.toContain("remove 0 Infinity");
    });

    it("widens the margin of a window without a frame, and stops at the limit", async () => {
      const { buffer, last, events, element, windows } = playing(0, 30, {
        source: { container: "matroska" },
      });
      element.seek(230);
      for (const margin of [undefined, 10, 20, 40]) {
        expect(last().request.marginSeconds).toBe(margin);
        await last().open({ seekSeconds: 220 });
        last().send(init());
        buffer().drain();
        last().end();
        buffer().drain();
      }
      expect(windows).toHaveLength(6);
      expect(last().request.marginSeconds).toBe(60);
      await last().open({ seekSeconds: 170 });
      last().end();
      expect(events.onFailure).toHaveBeenCalledWith({
        kind: "windowFailed",
        code: "noFrames",
        detail: null,
      });
    });

    it("widens the margin of a continuing window without a frame, and keeps the data", async () => {
      const { buffer, last, windows, element } = playing(0, 64, {
        source: { container: "matroska" },
      });
      last().end();
      buffer().drain();
      element.play(40);
      expect(windows).toHaveLength(2);
      await last().open({ seekSeconds: 69 });
      last().send(init());
      buffer().drain();
      last().end();
      buffer().drain();
      expect(windows).toHaveLength(3);
      expect(windows[2]?.request).toMatchObject({ marginSeconds: 10 });
      expect(buffer().log).not.toContain("remove 0 Infinity");
    });

    it("stops when the largest margin still lands after the target", () => {
      const { last, events, element } = playing(0, 30, {
        source: { container: "matroska" },
      });
      element.seek(100);
      for (const margin of [10, 20, 40, 60]) {
        last().send(concat(init(), media(101, 2)));
        expect(last().request.marginSeconds).toBe(margin);
      }
      last().send(concat(init(), media(101, 2)));
      expect(events.onFailure).toHaveBeenCalledWith(
        expect.objectContaining({ kind: "windowFailed", code: "seekMissed" }),
      );
    });

    it("ends the stream when a window ends early near the end of the file", async () => {
      const { mediaSource, buffer, last, controller } = setup({
        source: { container: "matroska", durationSeconds: 42 },
      });
      mediaSource.open();
      await last().open({ seekSeconds: null });
      last().send(concat(init(), media(0, 42)));
      buffer().drain();
      last().end();
      buffer().drain();
      expect(mediaSource.ends).toBe(1);
      expect(controller.lastFrameStart()).toBeCloseTo(41.96, 9);
    });

    it("goes on after an early end in the middle of the file", async () => {
      const { mediaSource, buffer, last, windows, element, controller } = setup({
        source: { container: "matroska" },
      });
      mediaSource.open();
      await last().open({ seekSeconds: null });
      last().send(concat(init(), media(0, 42)));
      buffer().drain();
      last().end();
      buffer().drain();
      expect(mediaSource.ends).toBe(0);
      expect(controller.lastFrameStart()).toBeNull();
      element.play(20);
      expect(windows[1]?.request.start).toEqual({ kind: "time", seconds: 52 });
    });
  });

  describe("failures", () => {
    it("reports a missing FFmpeg", async () => {
      const { mediaSource, last, events } = setup();
      mediaSource.open();
      await last().refuse(new PreviewWindowError("ffmpegNotFound"));
      expect(events.onFailure).toHaveBeenCalledWith({ kind: "ffmpegMissing" });
    });

    it("ignores a request that a newer one superseded", async () => {
      const { mediaSource, last, events } = setup();
      mediaSource.open();
      await last().refuse(new PreviewWindowError("superseded"));
      expect(events.onFailure).not.toHaveBeenCalled();
    });

    it("reports a refused request and a failed window", async () => {
      const refused = setup();
      refused.mediaSource.open();
      await refused.last().refuse(new PreviewWindowError("readFailed", "timed out"));
      expect(refused.events.onFailure).toHaveBeenCalledWith({
        kind: "windowFailed",
        code: "readFailed",
        detail: "timed out",
      });

      const failed = playing();
      failed.last().end({ status: "failed", detail: "Invalid data" });
      failed.buffer().drain();
      expect(failed.events.onFailure).toHaveBeenCalledWith({
        kind: "windowFailed",
        code: "ffmpegFailed",
        detail: "Invalid data",
      });
    });

    it("reports damaged fMP4", () => {
      const { mediaSource, last, events } = setup();
      mediaSource.open();
      last().send(new Uint8Array([0, 0, 0, 4, 0x6d, 0x6f, 0x6f, 0x76]));
      expect(events.onFailure).toHaveBeenCalledWith(
        expect.objectContaining({ kind: "windowFailed", code: "invalidResponse" }),
      );
    });

    it("stops its window without a report when an append fails, which the element reports", () => {
      const { buffer, last, events } = playing();
      buffer().appendBuffer = () => {
        throw new DOMException("The source buffer was removed.", "InvalidStateError");
      };
      last().send(media(30, 2));
      expect(last().closed).toBe(true);
      expect(events.onFailure).not.toHaveBeenCalled();
    });

    it("reports timestamps that decrease once", async () => {
      const { last, events, buffer } = playing();
      await last().open({ nonMonotonic: true });
      expect(events.onNonMonotonic).toHaveBeenCalledTimes(1);
      last().end({ nonMonotonic: true, next: { offset: 5, ptsMs: 1 } });
      buffer().drain();
      expect(events.onNonMonotonic).toHaveBeenCalledTimes(1);
    });
  });

  describe("the PCM of FLV windows", () => {
    it("holds the PCM until the window names its start, and keeps it after the fMP4 ends", async () => {
      const { mediaSource, last, events, buffer } = setup();
      mediaSource.open();
      const window = last();
      window.listener.onPcmChunk?.(new Uint8Array([1, 2]));
      expect(events.onPcm).not.toHaveBeenCalled();
      await window.open({ pcmStartSeconds: 10.04 });
      expect(events.onPcm).toHaveBeenCalledWith(1, 10.04, new Uint8Array([1, 2]));

      window.send(concat(init(), media(0, 30)));
      buffer().drain();
      window.end({ next: { offset: 5, ptsMs: 1 } });
      buffer().drain();
      window.listener.onPcmChunk?.(new Uint8Array([3]));
      expect(events.onPcm).toHaveBeenCalledTimes(2);
    });

    it("passes the end of the PCM on and closes the finished window", async () => {
      const harness = playing();
      await harness.last().open({ pcmStartSeconds: 10 });
      harness.last().end({ next: { offset: 5, ptsMs: 1 } });
      harness.buffer().drain();
      const end = { ...END, status: "failed" as const, detail: "Decoder not found" };
      harness.windows[0]?.listener.onPcmEnd?.(end);
      expect(harness.events.onPcmEnd).toHaveBeenCalledWith(end, 1);
      expect(harness.windows[0]?.closed).toBe(true);
    });

    it("keeps the video window when its PCM ends first", async () => {
      const { mediaSource, last, buffer, windows, element, events } = setup();
      mediaSource.open();
      const window = last();
      await window.open({ pcmStartSeconds: 10 });
      // The PCM process failed to start, before the remux wrote anything.
      window.listener.onPcmEnd?.({ ...END, status: "failed", detail: "spawn" });
      expect(events.onPcmEnd).toHaveBeenCalledTimes(1);
      expect(window.closed).toBe(false);
      window.send(concat(init(), media(0, 60)));
      buffer().drain();
      window.end({ next: { offset: 5, ptsMs: 70000 } });
      buffer().drain();
      // The window ended with its PCM already ended, so its session closed.
      expect(window.closed).toBe(true);
      element.play(31);
      expect(windows).toHaveLength(2);
    });

    it("closes the PCM of the windows before a seek, and on destroy", async () => {
      const harness = playing();
      await harness.last().open({ pcmStartSeconds: 10 });
      harness.last().end({ next: { offset: 5, ptsMs: 1 } });
      harness.buffer().drain();
      const finished = harness.windows[0];
      harness.element.seek(100);
      expect(finished?.closed).toBe(true);
      finished?.listener.onPcmChunk?.(new Uint8Array([3]));
      expect(harness.events.onPcm).not.toHaveBeenCalled();

      const other = playing();
      other.last().end({ next: { offset: 5, ptsMs: 1 } });
      other.buffer().drain();
      other.controller.destroy();
      expect(other.windows[0]?.closed).toBe(true);
    });
  });

  it("stops its window and detaches the MediaSource when destroyed", () => {
    const { mediaSource, element, last, revoked, controller } = setup();
    mediaSource.open();
    controller.destroy();
    expect(last().closed).toBe(true);
    expect(element.src).toBe("");
    expect(element.loads).toBe(1);
    expect(element.listenerCount()).toBe(0);
    expect(revoked).toEqual(["blob:preview"]);
    controller.destroy();
    expect(revoked).toHaveLength(1);
  });
});
