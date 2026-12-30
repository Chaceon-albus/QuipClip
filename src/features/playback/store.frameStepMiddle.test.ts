import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  vi,
  type MockInstance,
} from "vitest";
import { planBoundarySeek } from "@/components/layout/shortcutCommands";
import { getSourceRevisionKey } from "@/features/media";
import { canMarkIn } from "@/features/timeline";
import {
  formatElapsedTimecode,
  formatFrameTimecodeFromTicks,
  frameBoundaryMarginSeconds,
  isFrameGridExact,
} from "@/lib/timecode";
import type { Pts, Rational } from "@/types/project";
import { getDisplayedElapsedSeconds } from "./presentation";
import { scrubAudioController } from "./scrubAudio";
import { createPlaybackStore, hasVariableFrameRate, type PlaybackStore } from "./store";
import { aimed } from "./seekTestSupport";
import {
  createFakeVideo,
  fireSeeked,
  fps25,
  identityA,
  sourceA,
  tb25,
  tbNtsc,
} from "./storeTestSupport";
import { resolveTimecodeDisplay } from "./timecodeDisplay";
import type { PlaybackSource } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  // A container such as Matroska stores each PTS rounded to the millisecond, so a real frame can
  // start up to half a millisecond before or after its nominal start. A seek to the nominal start
  // of the next frame then often lands before that frame, and the element presents the frame
  // before it again. These tests simulate the element: it presents the last frame whose PTS is
  // not after the target, which is the frame that contains the target.
  describe("Nominal Step to the Middle of a Frame", () => {
    let requestSpy: MockInstance<typeof scrubAudioController.request>;

    beforeEach(() => {
      requestSpy = vi.spyOn(scrubAudioController, "request");
    });

    afterEach(() => {
      requestSpy.mockRestore();
    });

    // No interval of these rates is a whole number of milliseconds, so the frame boundary margin
    // of the timecode is one tick (ADR 028).
    const tbMs: Rational = { n: 1, d: 1000 };
    const TICK_SECONDS = 0.001;
    const SIMULATED_SECONDS = 10;
    const fps2997: Rational = { n: 30000, d: 1001 };
    const fps23976: Rational = { n: 24000, d: 1001 };
    const fps5994: Rational = { n: 60000, d: 1001 };

    /**
     * Matroska-like sources. `firstFrame` is the nominal frame of the first video frame. A first
     * frame after frame 0 has a rounded first PTS: 67 ms for frame 2 at 29.97 fps (66.73 ms),
     * 42 ms for frame 1 at 23.976 fps (41.71 ms) and 17 ms for frame 1 at 59.94 fps (16.68 ms).
     * Measured from that first PTS, a later frame can start up to one tick before its nominal
     * start.
     */
    const matroskaCases: { label: string; fps: Rational; firstFrame: number }[] = [
      { label: "29.97 fps, first frame 0", fps: fps2997, firstFrame: 0 },
      { label: "23.976 fps, first frame 0", fps: fps23976, firstFrame: 0 },
      { label: "59.94 fps, first frame 0", fps: fps5994, firstFrame: 0 },
      { label: "29.97 fps, first frame 2", fps: fps2997, firstFrame: 2 },
      { label: "23.976 fps, first frame 1", fps: fps23976, firstFrame: 1 },
      { label: "59.94 fps, first frame 1", fps: fps5994, firstFrame: 1 },
    ];

    /** A source with frame PTS values `ptsTicks` in `timeBase`, calibrated on its first frame. */
    interface SimulatedSource {
      readonly source: PlaybackSource;
      readonly identity: string;
      readonly ptsTicks: readonly number[];
      readonly startSeconds: readonly number[];
    }

    /**
     * Frame i is nominal frame firstFrame + i. It starts at its nominal start, rounded to the
     * nearest tick with a tie away from zero, as the FFmpeg rescale in a muxer does. Integer
     * arithmetic keeps the rounding exact.
     *
     * The browser timeline starts at 0 and presents the first frame at its PTS. The browser time
     * of a later frame is the conversion ptsToMediaTime makes from that calibration anchor, so a
     * seek to a PTS lands exactly on the start of its frame.
     */
    function simulateSource(
      fps: Rational,
      timeBase: Rational,
      frameCount: number,
      firstFrame = 0,
    ): SimulatedSource {
      const ptsTicks: number[] = [];
      for (let i = 0; i < frameCount; i++) {
        const numerator = (firstFrame + i) * fps.d * timeBase.d;
        const denominator = fps.n * timeBase.n;
        const quotient = Math.floor(numerator / denominator);
        const remainder = numerator - quotient * denominator;
        ptsTicks.push(2 * remainder >= denominator ? quotient + 1 : quotient);
      }
      const anchor = (ptsTicks[0] * timeBase.n) / timeBase.d;
      const startSeconds = ptsTicks.map(
        (ticks) => anchor + ((ticks - ptsTicks[0]) * timeBase.n) / timeBase.d,
      );
      const source: PlaybackSource = {
        path: `/media/sim-${fps.n}-${fps.d}-${timeBase.d}-${firstFrame}.mkv`,
        size: 4096,
        mtime: 1724977000,
        videoTimeBase: timeBase,
        videoStartPts: String(ptsTicks[0]) as Pts,
        avgFrameRate: fps,
        rFrameRate: fps,
        approximateDurationSeconds: (frameCount * fps.d) / fps.n,
      };
      return { source, identity: getSourceRevisionKey(source), ptsTicks, startSeconds };
    }

    /** The frame the simulated element presents for a target: the one that contains it. */
    function presentedIndex(startSeconds: readonly number[], target: number): number {
      let index = 0;
      while (index + 1 < startSeconds.length && startSeconds[index + 1] <= target) {
        index++;
      }
      return index;
    }

    /** The frame timecode of frame k: its exact nominal start, k * fps.d / fps.n seconds. */
    function frameLabel(fps: Rational, k: number): string {
      return formatFrameTimecodeFromTicks(
        BigInt(k) * BigInt(fps.d),
        { n: 1, d: fps.n },
        fps,
      );
    }

    function attachSimulated(
      store: PlaybackStore,
      sim: SimulatedSource,
      video: ReturnType<typeof createFakeVideo>,
    ): void {
      store.getState().attach(sim.source, video);
      video.readyState = 1;
      store.getState().syncReady(sim.identity, video);
      store.getState().syncPresentedFrame(sim.identity, sim.startSeconds[0], 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
    }

    /** Reports the frame the element presents for its position, as RVFC does. */
    function presentFrameAtPosition(
      store: PlaybackStore,
      sim: SimulatedSource,
      video: ReturnType<typeof createFakeVideo>,
    ): number {
      const index = presentedIndex(sim.startSeconds, video.currentTime);
      store
        .getState()
        .syncPresentedFrame(sim.identity, sim.startSeconds[index], index + 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe(
        String(sim.ptsTicks[index]),
      );
      return index;
    }

    /** Completes the running seek, and the element presents the frame that contains its target. */
    function settleOnTarget(
      store: PlaybackStore,
      sim: SimulatedSource,
      video: ReturnType<typeof createFakeVideo>,
    ): number {
      fireSeeked(store, sim.identity, video);
      return presentFrameAtPosition(store, sim, video);
    }

    /** Seeks to the start of frame k, as Home or a go-to-mark does, and settles there. */
    function goToFrameStart(
      store: PlaybackStore,
      sim: SimulatedSource,
      video: ReturnType<typeof createFakeVideo>,
      k: number,
    ): void {
      store.getState().seekToPts(String(sim.ptsTicks[k]) as Pts);
      expect(video.currentTime).toBe(aimed(sim.startSeconds[k]));
      expect(settleOnTarget(store, sim, video)).toBe(k);
    }

    /** The position the playhead and the pending In region show now (ADR 022). */
    function displayedSeconds(store: PlaybackStore, sim: SimulatedSource): number {
      return getDisplayedElapsedSeconds(
        store.getState(),
        sim.source.videoStartPts,
        sim.source.videoTimeBase,
      );
    }

    /**
     * The timecode the preview shows now: the displayed position of ADR 022, in the frame
     * format that ADR 028 resolves for the source, with its frame boundary margin.
     */
    function displayedLabel(store: PlaybackStore, sim: SimulatedSource): string {
      const display = resolveTimecodeDisplay("frames", sim.source);
      expect(display.format).toBe("frames");
      return formatElapsedTimecode(displayedSeconds(store, sim), display);
    }

    /** The browser target of the last cue, which is the target the element receives. */
    function lastCueTarget(): number {
      const call = requestSpy.mock.lastCall;
      expect(call).toBeDefined();
      return call?.[0] ?? Number.NaN;
    }

    it.each(matroskaCases)(
      "$label: a step from each real frame start presents the next or the previous real frame",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        // Control: the old target, the start position plus one nominal interval, lands before
        // the next real frame for many of these frames.
        let nominalStartRepeats = 0;
        for (let k = 0; k + 1 < frameCount; k++) {
          if (
            presentedIndex(sim.startSeconds, sim.startSeconds[k] + fps.d / fps.n) === k
          ) {
            nominalStartRepeats++;
          }
        }
        expect(nominalStartRepeats).toBeGreaterThan(frameCount / 4);

        for (let k = 0; k + 1 < frameCount; k++) {
          goToFrameStart(store, sim, video, k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));

          store.getState().seekNominal(1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k + 1);
          // The display target is the nominal start of the target frame, so the timecode names
          // the frame that the callback then reports (ADR 022, ADR 028), and the playhead moves
          // less than one tick when that frame arrives.
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 1));
          const pendingSeconds = displayedSeconds(store, sim);
          expect(settleOnTarget(store, sim, video)).toBe(k + 1);
          expect(store.getState().seekTargetSeconds).toBeNull();
          expect(Math.abs(displayedSeconds(store, sim) - pendingSeconds)).toBeLessThan(
            TICK_SECONDS,
          );
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 1));

          if (k > 0) {
            goToFrameStart(store, sim, video, k);
            store.getState().seekNominal(-1);
            expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k - 1);
            expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k - 1));
            expect(settleOnTarget(store, sim, video)).toBe(k - 1);
          }
        }
      },
    );

    it.each(matroskaCases)(
      "$label: a step while a seek to a real frame start is pending counts from that frame",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        // No frame is on screen for the pending seek, so the start frame comes from its target,
        // a real frame start. Measured from a rounded first PTS, that start can lie up to one
        // tick before its nominal start, and the one-tick margin keeps it in its own frame.
        for (let k = 0; k + 1 < frameCount; k++) {
          const direction = k > 0 && k % 2 === 0 ? -1 : 1;
          store.getState().seekToPts(String(sim.ptsTicks[k]) as Pts);
          expect(video.seeking).toBe(true);
          store.getState().seekNominal(direction);
          expect(presentedIndex(sim.startSeconds, lastCueTarget())).toBe(k + direction);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + direction));
          fireSeeked(store, sim.identity, video);
          expect(settleOnTarget(store, sim, video)).toBe(k + direction);
        }
      },
    );

    it.each(matroskaCases)(
      "$label: repeated steps, each after its frame arrives, advance one real frame each, and the playhead never moves back",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        // Each seek settles, and the callback of its frame arrives after the seeked event and
        // clears the display target. Each press therefore starts from the frame on screen. The
        // displayed position moves forward by about one frame for each press, and less than one
        // tick when the frame arrives.
        let settledSeconds = displayedSeconds(store, sim);
        for (let k = 1; k < frameCount; k++) {
          store.getState().seekNominal(1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          const pendingSeconds = displayedSeconds(store, sim);
          expect(pendingSeconds).toBeGreaterThan(settledSeconds);
          expect(settleOnTarget(store, sim, video)).toBe(k);
          settledSeconds = displayedSeconds(store, sim);
          expect(Math.abs(settledSeconds - pendingSeconds)).toBeLessThan(TICK_SECONDS);
        }
        for (let k = frameCount - 2; k >= 0; k--) {
          store.getState().seekNominal(-1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          const pendingSeconds = displayedSeconds(store, sim);
          expect(pendingSeconds).toBeLessThan(settledSeconds);
          expect(settleOnTarget(store, sim, video)).toBe(k);
          settledSeconds = displayedSeconds(store, sim);
          expect(Math.abs(settledSeconds - pendingSeconds)).toBeLessThan(TICK_SECONDS);
        }
        // One cue for each press (ADR 019, ADR 021).
        expect(requestSpy).toHaveBeenCalledTimes(2 * (frameCount - 1));
      },
    );

    // RVFC can report the new frame before the element fires `seeked`. That callback keeps the
    // display target, and a paused element may present no later frame. The frame holds the
    // middle target that the element reports as currentTime, so `seeked` clears the target
    // (ADR 022), and the next press starts from the frame on screen. The frame starts can lie
    // one tick away from their nominal starts, and the frame of each target is still found.
    it.each(matroskaCases)(
      "$label: repeated steps whose frame arrived before seeked clear the target at seeked and advance one real frame each",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        const settleCallbackFirst = (): number => {
          expect(video.seeking).toBe(true);
          const index = presentFrameAtPosition(store, sim, video);
          expect(store.getState().seekTargetSeconds).not.toBeNull();
          fireSeeked(store, sim.identity, video);
          expect(store.getState().seekTargetSeconds).toBeNull();
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, index));
          return index;
        };

        store.getState().seekNominal(1);
        expect(settleCallbackFirst()).toBe(1);
        for (let k = 2; k < frameCount; k++) {
          store.getState().seekNominal(1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          expect(settleCallbackFirst()).toBe(k);
        }
        for (let k = frameCount - 2; k >= 0; k--) {
          store.getState().seekNominal(-1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          expect(settleCallbackFirst()).toBe(k);
        }
      },
    );

    // A seek to a stored PTS, such as Go to In, lands on the real start of its frame. Its callback
    // can run before `seeked`, and so can a late callback of the frame before it. Measured from a
    // rounded first PTS, a real start can lie one tick away from its nominal start, so the next
    // real start can lie less than one interval after a frame start. A test on seconds alone
    // would then take the late callback for the frame on screen. The index of the frame tells
    // the two apart.
    it.each(matroskaCases)(
      "$label: a seek to each real frame start clears the target at seeked on its own frame, and a late callback of the frame before keeps it",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        let shortGaps = 0;
        for (let k = 1; k < frameCount; k++) {
          const pts = String(sim.ptsTicks[k]) as Pts;
          if (sim.startSeconds[k] - sim.startSeconds[k - 1] < fps.d / fps.n) {
            shortGaps++;
          }

          // The late callback of frame k - 1 runs during the seek to frame k.
          goToFrameStart(store, sim, video, k - 1);
          store.getState().seekToPts(pts);
          store
            .getState()
            .syncPresentedFrame(sim.identity, sim.startSeconds[k - 1], k + 1, video);
          fireSeeked(store, sim.identity, video);
          expect(store.getState().seekTargetSeconds).not.toBeNull();
          expect(presentFrameAtPosition(store, sim, video)).toBe(k);
          expect(store.getState().seekTargetSeconds).toBeNull();

          // The callback of frame k runs during the seek to it.
          goToFrameStart(store, sim, video, k - 1);
          store.getState().seekToPts(pts);
          expect(presentFrameAtPosition(store, sim, video)).toBe(k);
          fireSeeked(store, sim.identity, video);
          expect(store.getState().seekTargetSeconds).toBeNull();
          expect(planBoundarySeek(store.getState(), true, pts, null)).toBeNull();
        }
        // Control: for many frames the next real start lies less than one interval later.
        expect(shortGaps).toBeGreaterThan(frameCount / 4);
      },
    );

    // A late frame callback can report the old frame while the seek of a step still runs. The
    // display target is still set, so the next press starts from the pending middle target and
    // not from that old frame. From the old frame it would aim at the pending target itself,
    // and the edge rule would drop the press.
    it.each(matroskaCases)(
      "$label: a press after a late callback of the old frame during a step still moves one frame",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        for (let k = 0; k + 2 < frameCount; k++) {
          goToFrameStart(store, sim, video, k);
          requestSpy.mockClear();
          const setsBefore = video.currentTimeSets;

          // The step to frame k + 1 is in flight.
          store.getState().seekNominal(1);
          expect(video.seeking).toBe(true);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k + 1);

          // The late callback of frame k arrives while the seek runs. It sets presentedFrame,
          // and the display target stays.
          store
            .getState()
            .syncPresentedFrame(sim.identity, sim.startSeconds[k], k + 2, video);
          expect(store.getState().presentedFrame?.inferredSourcePts).toBe(
            String(sim.ptsTicks[k]),
          );
          expect(store.getState().seekTargetSeconds).not.toBeNull();

          // The next press still moves one frame: it queues the middle of frame k + 2.
          store.getState().seekNominal(1);
          expect(requestSpy).toHaveBeenCalledTimes(2);
          expect(presentedIndex(sim.startSeconds, lastCueTarget())).toBe(k + 2);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 2));
          expect(video.currentTimeSets).toBe(setsBefore + 1);

          // The seeked event starts the queued seek, and the element presents frame k + 2.
          fireSeeked(store, sim.identity, video);
          expect(video.currentTimeSets).toBe(setsBefore + 2);
          expect(settleOnTarget(store, sim, video)).toBe(k + 2);
        }
      },
    );

    it.each(matroskaCases)(
      "$label: presses during a pending seek build on the pending middle target, one frame each",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        const presses = 90;

        // The first press seeks at once. The element then reports seeking until fireSeeked, so
        // every later press replaces the queued seek and steps from its target (ADR 022).
        for (let k = 1; k <= presses; k++) {
          store.getState().seekNominal(1);
          expect(presentedIndex(sim.startSeconds, lastCueTarget())).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
        }
        expect(video.currentTimeSets).toBe(1);
        for (let k = presses - 1; k >= presses - 30; k--) {
          store.getState().seekNominal(-1);
          expect(presentedIndex(sim.startSeconds, lastCueTarget())).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
        }
        expect(video.currentTimeSets).toBe(1);
        expect(requestSpy).toHaveBeenCalledTimes(presses + 30);

        // The seeked event starts the last queued seek, and the element presents its frame.
        fireSeeked(store, sim.identity, video);
        expect(video.currentTimeSets).toBe(2);
        expect(settleOnTarget(store, sim, video)).toBe(presses - 30);
      },
    );

    it.each(matroskaCases)(
      "$label: a step of ten frames is one request that presents the tenth real frame",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        for (let k = 0; k + 10 < frameCount; k++) {
          goToFrameStart(store, sim, video, k);
          requestSpy.mockClear();
          const setsBefore = video.currentTimeSets;

          store.getState().seekNominal(10);
          expect(video.currentTimeSets).toBe(setsBefore + 1);
          expect(requestSpy).toHaveBeenCalledTimes(1);
          expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, 1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k + 10);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 10));
          expect(settleOnTarget(store, sim, video)).toBe(k + 10);

          // Ten frames back from the frame on screen is the frame the step started on.
          store.getState().seekNominal(-10);
          expect(video.currentTimeSets).toBe(setsBefore + 2);
          expect(requestSpy).toHaveBeenCalledTimes(2);
          expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, -1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(settleOnTarget(store, sim, video)).toBe(k);
        }
      },
    );

    // After a click or a drag release, currentTime is the requested position, anywhere in the
    // frame on screen, and it can lie one tick before the next real frame start. The frame on
    // screen, which RVFC reported, is then the start of the step.
    it.each(matroskaCases)(
      "$label: a step after a click one tick before the next real frame start counts from the frame on screen",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        const margin = frameBoundaryMarginSeconds(fps, tbMs);
        const origin = sim.startSeconds[0];

        // Control: the frame of that position after the margin is the next frame for many of
        // these frames.
        let nextFrameCount = 0;
        for (let k = 0; k + 2 < frameCount; k++) {
          const clickSeconds = (sim.ptsTicks[k + 1] - 1 - sim.ptsTicks[0]) / 1000;
          if (Math.floor(((clickSeconds + margin) * fps.n) / fps.d) === k + 1) {
            nextFrameCount++;
          }
        }
        expect(nextFrameCount).toBeGreaterThan(frameCount / 10);

        for (let k = 0; k + 2 < frameCount; k++) {
          const direction = k > 0 && k % 2 === 1 ? -1 : 1;
          // The click asks for the PTS one tick before the next frame starts.
          store.getState().seekToPts(String(sim.ptsTicks[k + 1] - 1) as Pts);
          expect(video.currentTime).toBeCloseTo(
            aimed(origin + (sim.ptsTicks[k + 1] - 1 - sim.ptsTicks[0]) / 1000),
            12,
          );
          expect(settleOnTarget(store, sim, video)).toBe(k);

          store.getState().seekNominal(direction);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(
            k + direction,
          );
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + direction));
          expect(settleOnTarget(store, sim, video)).toBe(k + direction);
        }
      },
    );

    it.each(matroskaCases)(
      "$label: a step after a pause 0.3 ms before the next real frame start counts from the frame on screen",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        const margin = frameBoundaryMarginSeconds(fps, tbMs);
        const origin = sim.startSeconds[0];

        // Control: the frame of that position after the margin is the next frame for most of
        // these frames.
        let nextFrameCount = 0;
        for (let k = 0; k + 2 < frameCount; k++) {
          const pausedSeconds = sim.startSeconds[k + 1] - 0.0003 - origin;
          if (Math.floor(((pausedSeconds + margin) * fps.n) / fps.d) === k + 1) {
            nextFrameCount++;
          }
        }
        expect(nextFrameCount).toBeGreaterThan(frameCount / 2);

        for (let k = 0; k + 2 < frameCount; k++) {
          const direction = k > 0 && k % 2 === 1 ? -1 : 1;
          // Playback presents frame k and pauses 0.3 ms before frame k + 1 starts.
          store.getState().play();
          video.currentTime = sim.startSeconds[k + 1] - 0.0003;
          video.seeking = false;
          expect(presentFrameAtPosition(store, sim, video)).toBe(k);
          store.getState().pause();
          expect(store.getState().seekTargetSeconds).toBeNull();

          store.getState().seekNominal(direction);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(
            k + direction,
          );
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + direction));
          expect(settleOnTarget(store, sim, video)).toBe(k + direction);
        }
      },
    );

    // Without a calibration no frame grid is known. The start of the timeline is not a frame
    // boundary when the audio starts first, so the step moves the position by the nominal
    // interval, as before the grid existed.
    it("without a calibration, steps on an audio-first source advance one real frame each", () => {
      const fps = fps2997;
      const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
      // The first video frame starts 17 ms after the start of the timeline.
      const startSeconds: number[] = [];
      for (let i = 0; i < frameCount; i++) {
        const numerator = i * fps.d * 1000;
        const quotient = Math.floor(numerator / fps.n);
        const remainder = numerator - quotient * fps.n;
        startSeconds.push(
          (17 + (2 * remainder >= fps.n ? quotient + 1 : quotient)) / 1000,
        );
      }
      const source: PlaybackSource = {
        path: "/media/audio-first.mkv",
        size: 4096,
        mtime: 1724977000,
        videoTimeBase: tbMs,
        videoStartPts: null,
        avgFrameRate: fps,
        rFrameRate: fps,
        approximateDurationSeconds: (frameCount * fps.d) / fps.n,
      };
      const identity = getSourceRevisionKey(source);
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(source, video);
      video.readyState = 1;
      store.getState().syncReady(identity, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      // Control: middle targets on a grid from the start of the timeline repeat or skip a frame
      // for many presses.
      let gridErrors = 0;
      for (let p = 1; p + 1 < frameCount; p++) {
        const before = presentedIndex(startSeconds, ((p - 0.5) * fps.d) / fps.n);
        const after = presentedIndex(startSeconds, ((p + 0.5) * fps.d) / fps.n);
        if (after - before !== 1) {
          gridErrors++;
        }
      }
      expect(gridErrors).toBeGreaterThan(frameCount / 5);

      let previous = presentedIndex(startSeconds, video.currentTime);
      for (let p = 1; p + 1 < frameCount; p++) {
        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo((p * fps.d) / fps.n, 9);
        const shown = presentedIndex(startSeconds, video.currentTime);
        if (p > 1) {
          expect(shown).toBe(previous + 1);
        }
        previous = shown;
        fireSeeked(store, identity, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
      }
      for (let p = frameCount - 3; p >= 1; p--) {
        store.getState().seekNominal(-1);
        const shown = presentedIndex(startSeconds, video.currentTime);
        expect(shown).toBe(previous - 1);
        previous = shown;
        fireSeeked(store, identity, video);
      }
    });

    /**
     * A calibrated source whose frames start at `ptsTicks` in `timeBase`, with the rates the
     * probe reports. The browser presents the first frame at its PTS.
     */
    function calibratedSourceFromPts(
      ptsTicks: readonly number[],
      timeBase: Rational,
      avgFrameRate: Rational,
      rFrameRate: Rational,
      path: string,
    ): SimulatedSource {
      const anchor = (ptsTicks[0] * timeBase.n) / timeBase.d;
      const startSeconds = ptsTicks.map(
        (ticks) => anchor + ((ticks - ptsTicks[0]) * timeBase.n) / timeBase.d,
      );
      const last = startSeconds[startSeconds.length - 1];
      const source: PlaybackSource = {
        path,
        size: 4096,
        mtime: 1724977000,
        videoTimeBase: timeBase,
        videoStartPts: String(ptsTicks[0]) as Pts,
        avgFrameRate,
        rFrameRate,
        approximateDurationSeconds:
          last - anchor + (avgFrameRate.d / avgFrameRate.n) * 2,
      };
      return { source, identity: getSourceRevisionKey(source), ptsTicks, startSeconds };
    }

    /**
     * Off the frame grid, a step moves the position by the nominal interval. From each real
     * frame start it therefore presents the same frame or the next one, and never skips one.
     */
    function expectRelativeStepsFromEachFrameStart(
      sim: SimulatedSource,
      rate: Rational,
    ): void {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachSimulated(store, sim, video);
      const interval = rate.d / rate.n;
      let skipped = 0;
      for (let k = 0; k + 2 < sim.startSeconds.length; k++) {
        goToFrameStart(store, sim, video, k);
        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo(
          aimed(sim.startSeconds[k] + interval),
          12,
        );
        // The display target is the target itself, counted from the calibrated first frame.
        expect(store.getState().seekTargetSeconds).toBeCloseTo(
          video.currentTime - sim.startSeconds[0],
          12,
        );
        const shown = settleOnTarget(store, sim, video);
        expect(shown === k || shown === k + 1).toBe(true);
        if (shown > k + 1) {
          skipped++;
        }
      }
      expect(skipped).toBe(0);
    }

    /**
     * What single presses from each real frame start would do on the frame grid: round the
     * frame on screen to its nominal frame and aim at the middle of the next one. `wrong`
     * counts the presses that do not present the next frame, and `skipped` the presses that
     * present a later one.
     */
    function gridOutcomes(
      sim: SimulatedSource,
      rate: Rational,
    ): { wrong: number; skipped: number } {
      const origin = sim.startSeconds[0];
      let wrong = 0;
      let skipped = 0;
      for (let k = 0; k + 2 < sim.startSeconds.length; k++) {
        const exact = ((sim.startSeconds[k] - origin) * rate.n) / rate.d;
        const target = origin + ((2 * Math.round(exact) + 3) * rate.d) / (2 * rate.n);
        const shown = presentedIndex(sim.startSeconds, target);
        if (shown !== k + 1) {
          wrong++;
        }
        if (shown > k + 1) {
          skipped++;
        }
      }
      return { wrong, skipped };
    }

    /** PTS of nominal frames `first` to `first + count - 1`, each rounded to the time base. */
    function roundedPts(
      rate: Rational,
      timeBase: Rational,
      first: number,
      count: number,
      keep: (k: number) => boolean = () => true,
    ): number[] {
      const ptsTicks: number[] = [];
      for (let k = first; k < first + count; k++) {
        if (keep(k)) {
          const numerator = k * rate.d * timeBase.d;
          const denominator = rate.n * timeBase.n;
          const quotient = Math.floor(numerator / denominator);
          const remainder = numerator - quotient * denominator;
          ptsTicks.push(2 * remainder >= denominator ? quotient + 1 : quotient);
        }
      }
      return ptsTicks;
    }

    it("at a variable frame rate, a calibrated step keeps the relative target and never skips a frame", () => {
      // A 30 fps stream that drops 5% of its frames at pseudo-random places. The real rate is
      // 30 fps, and the average rate is the kept frames over the duration. The probe reports
      // both, and they differ, so the rate is variable.
      let seed = 12345;
      const random = (): number => {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        return seed / 2147483648;
      };
      const rFrameRate: Rational = { n: 30, d: 1 };
      const ptsTicks = roundedPts(
        rFrameRate,
        tbMs,
        0,
        3000,
        (k) => k === 0 || random() >= 0.05,
      );
      const avgFrameRate: Rational = { n: ptsTicks.length, d: 100 };
      const sim = calibratedSourceFromPts(
        ptsTicks,
        tbMs,
        avgFrameRate,
        rFrameRate,
        "/media/dropped.mkv",
      );
      expect(hasVariableFrameRate(sim.source)).toBe(true);
      // Control: the frame grid of the average rate would skip frames for many presses.
      expect(gridOutcomes(sim, avgFrameRate).skipped).toBeGreaterThan(
        sim.startSeconds.length / 20,
      );

      expectRelativeStepsFromEachFrameStart(sim, avgFrameRate);
    });

    it("on a time base where the frame grid is not exact, a calibrated step keeps the relative target", () => {
      // 29.97 fps at 1/50: each PTS is the nominal start rounded to 20 ms, and the first frame
      // is nominal frame 29, at 0.96 s. Measured from that rounded first PTS, a real start can
      // lie more than half a frame from its nominal start.
      const rate = fps2997;
      const timeBase: Rational = { n: 1, d: 50 };
      expect(isFrameGridExact(rate, timeBase)).toBe(false);
      const sim = calibratedSourceFromPts(
        roundedPts(rate, timeBase, 29, 600),
        timeBase,
        rate,
        rate,
        "/media/coarse.avi",
      );
      expect(hasVariableFrameRate(sim.source)).toBe(false);
      // Control: rounding the frame on screen to the nominal grid would name the wrong frame
      // for many presses.
      expect(gridOutcomes(sim, rate).wrong).toBeGreaterThan(
        sim.startSeconds.length / 20,
      );

      expectRelativeStepsFromEachFrameStart(sim, rate);
    });

    // During playback currentTime can run ahead of the frame that RVFC reported last. A step
    // starts from the frame on screen, so its target can lie behind currentTime, and it must
    // still seek. The rule that a step never moves against its direction applies only to a
    // start position outside the bounds.
    describe("A Step from the Frame on Screen Against currentTime", () => {
      const k = 40;

      function playingOnFrame(
        store: PlaybackStore,
        sim: SimulatedSource,
        video: ReturnType<typeof createFakeVideo>,
        currentTime: number,
      ): void {
        attachSimulated(store, sim, video);
        store.getState().play();
        video.currentTime = sim.startSeconds[k];
        video.seeking = false;
        expect(presentFrameAtPosition(store, sim, video)).toBe(k);
        video.currentTime = currentTime;
        video.seeking = false;
        expect(store.getState().isPlaying).toBe(true);
        expect(store.getState().seekTargetSeconds).toBeNull();
        requestSpy.mockClear();
      }

      it("a step forward seeks to the middle of the next frame when currentTime is past it", () => {
        const fps = fps2997;
        const sim = simulateSource(fps, tbMs, 120);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        const nextMiddle = ((2 * (k + 1) + 1) * fps.d) / (2 * fps.n);
        playingOnFrame(store, sim, video, nextMiddle + 0.005);
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBeCloseTo(nextMiddle, 12);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, 1);
        expect(store.getState().isPlaying).toBe(false);
        expect(settleOnTarget(store, sim, video)).toBe(k + 1);
      });

      it("a step back seeks to the middle of the previous frame when currentTime is before it", () => {
        const fps = fps2997;
        const sim = simulateSource(fps, tbMs, 120);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        const previousMiddle = ((2 * (k - 1) + 1) * fps.d) / (2 * fps.n);
        playingOnFrame(store, sim, video, previousMiddle - 0.005);
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(-1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBeCloseTo(previousMiddle, 12);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, -1);
        expect(store.getState().isPlaying).toBe(false);
        expect(settleOnTarget(store, sim, video)).toBe(k - 1);
      });
    });

    it("at 29.97 fps, a step back from the middle of the first frame does nothing", () => {
      const fps = fps2997;
      const sim = simulateSource(fps, tbMs, 60);
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachSimulated(store, sim, video);

      // At the calibrated first frame, a step back is at the edge.
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(0);

      // Forward to frame 1, then back to the middle of frame 0.
      store.getState().seekNominal(1);
      expect(settleOnTarget(store, sim, video)).toBe(1);
      store.getState().seekNominal(-1);
      expect(video.currentTime).toBeCloseTo((0.5 * fps.d) / fps.n, 12);
      expect(settleOnTarget(store, sim, video)).toBe(0);
      const presented = store.getState().presentedFrame;
      const setsBefore = video.currentTimeSets;
      requestSpy.mockClear();

      // The clamp pulls each target back to the start of frame 0, the frame on screen. A seek
      // there could bring no frame callback (ADR 022), so the presses do nothing.
      store.getState().seekNominal(-1);
      store.getState().seekNominal(-10);
      expect(video.currentTimeSets).toBe(setsBefore);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
      expect(canMarkIn("ready", store.getState().presentedFrame, true)).toBe(true);

      // A step forward still moves.
      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(settleOnTarget(store, sim, video)).toBe(1);
    });

    it("at 29.97 fps, a step that the end position clamps inside the frame on screen does nothing", () => {
      const fps = fps2997;
      // Sixty frames. The last frame, 59, starts at 1.969 s. The element reports a duration of
      // 1.99 s, which lies inside that frame.
      const sim = simulateSource(fps, tbMs, 60);
      expect(sim.startSeconds[59]).toBe(1.969);
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 1.99 });
      attachSimulated(store, sim, video);
      store.getState().syncBrowserDuration(sim.identity, video);
      expect(store.getState().runtimeBrowserDurationSeconds).toBe(1.99);

      // Ten frames from frame 55 pass the end, so the target clamps to the end position, which
      // presents the last frame. The display target is the nominal start of the frame that
      // contains the end position, so the playhead does not move back when that frame arrives.
      goToFrameStart(store, sim, video, 55);
      store.getState().seekNominal(10);
      expect(video.currentTime).toBe(1.99);
      expect(store.getState().seekTargetSeconds).toBe((59 * fps.d) / fps.n);
      expect(displayedLabel(store, sim)).toBe(frameLabel(fps, 59));
      const pendingSeconds = displayedSeconds(store, sim);
      expect(settleOnTarget(store, sim, video)).toBe(59);
      expect(Math.abs(displayedSeconds(store, sim) - pendingSeconds)).toBeLessThan(
        TICK_SECONDS,
      );
      const setsBefore = video.currentTimeSets;
      requestSpy.mockClear();

      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(setsBefore);
      expect(requestSpy).not.toHaveBeenCalled();

      // Back to frame 58, then forward to the middle of the last frame.
      store.getState().seekNominal(-1);
      expect(settleOnTarget(store, sim, video)).toBe(58);
      store.getState().seekNominal(1);
      expect(video.currentTime).toBeCloseTo((59.5 * fps.d) / fps.n, 12);
      expect(settleOnTarget(store, sim, video)).toBe(59);
      const presented = store.getState().presentedFrame;
      const setsAtLast = video.currentTimeSets;
      requestSpy.mockClear();

      // The clamp pulls the target to 1.99 s. That is a different position in the same frame,
      // so the presses do nothing.
      store.getState().seekNominal(1);
      store.getState().seekNominal(10);
      expect(video.currentTimeSets).toBe(setsAtLast);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
    });

    // At an integer rate with a time base whose ticks divide the interval, each frame starts on
    // its nominal start, so the old target was the start of the next frame. The middle target
    // lies in that same frame.
    it.each([
      { label: "1/25", timeBase: { n: 1, d: 25 } },
      { label: "1/1000", timeBase: { n: 1, d: 1000 } },
      { label: "1/12800", timeBase: { n: 1, d: 12800 } },
    ])(
      "at 25 fps with time base $label, a step presents the same frame as before",
      ({ timeBase }) => {
        const fps: Rational = { n: 25, d: 1 };
        const frameCount = 250;
        const sim = simulateSource(fps, timeBase, frameCount);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        for (let k = 0; k + 1 < frameCount; k++) {
          goToFrameStart(store, sim, video, k);
          // The old target, (k + 1) / 25, was the nominal start of frame k + 1, and here also
          // its real start.
          expect(sim.startSeconds[k + 1]).toBeCloseTo((k + 1) / 25, 12);

          store.getState().seekNominal(1);
          expect(video.currentTime).toBeCloseTo((k + 1.5) / 25, 12);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k + 1);
          // The display target is the nominal start, the position the old step displayed.
          expect(store.getState().seekTargetSeconds).toBeCloseTo((k + 1) / 25, 12);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 1));
          expect(settleOnTarget(store, sim, video)).toBe(k + 1);

          if (k > 0) {
            goToFrameStart(store, sim, video, k);
            store.getState().seekNominal(-1);
            expect(video.currentTime).toBeCloseTo((k - 0.5) / 25, 12);
            expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k - 1);
            expect(settleOnTarget(store, sim, video)).toBe(k - 1);
          }
        }
      },
    );

    // While the calibration holds, a step displays its target from the calibrated first frame.
    // Without a calibration, the playhead counts from the start of the timeline.
    describe("A Pending Display Target When the Calibration Stops Holding", () => {
      /** Attaches sourceA (25 fps) whose first frame lies 0.08 s after the timeline start. */
      function attachLateFirstFrame(
        store: PlaybackStore,
        video: ReturnType<typeof createFakeVideo>,
      ): void {
        store.getState().attach(sourceA, video);
        video.readyState = 1;
        store.getState().syncReady(identityA, video);
        store.getState().syncPresentedFrame(identityA, 0.08, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
      }

      it("moves to the timeline axis when a callback refuses the calibration during the seek", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachLateFirstFrame(store, video);

        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo(0.14, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
        expect(video.seeking).toBe(true);

        // A distinct frame that infers the same PTS refuses the calibration (ADR 003) while the
        // seek still runs. The target now counts from the start of the timeline.
        store.getState().syncPresentedFrame(identityA, 0.09, 2, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.14, 9);

        // The seeked event clears it, as for every seek without a calibration.
        fireSeeked(store, identityA, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("moves to the timeline axis when frame callbacks stop being available during the seek", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachLateFirstFrame(store, video);

        store.getState().seekNominal(2);
        expect(video.currentTime).toBeCloseTo(0.18, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);

        store.getState().syncPresentationUnavailable(identityA, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.18, 9);
      });

      it("does not write a target when no seek is pending", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachLateFirstFrame(store, video);
        expect(store.getState().seekTargetSeconds).toBeNull();

        store.getState().syncPresentationUnavailable(identityA, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().seekTargetSeconds).toBeNull();
      });
    });

    // A typed frame timecode goes to nominal frame J of the grid with the frame step of
    // seekNominal and an absolute target frame (ADR 022, ADR 028).
    describe("seekToFrameIndex", () => {
      let stopSpy: MockInstance<typeof scrubAudioController.stop>;

      beforeEach(() => {
        stopSpy = vi.spyOn(scrubAudioController, "stop");
      });

      afterEach(() => {
        stopSpy.mockRestore();
      });

      /** Sources on an exact grid: Matroska milliseconds, and fine time bases. */
      const gridCases: {
        label: string;
        fps: Rational;
        timeBase: Rational;
        firstFrame: number;
      }[] = [
        ...matroskaCases.map((entry) => ({ ...entry, timeBase: tbMs })),
        { label: "25 fps, 1/1000", fps: fps25, timeBase: tbMs, firstFrame: 0 },
        {
          label: "24 fps, 1/1000",
          fps: { n: 24, d: 1 },
          timeBase: tbMs,
          firstFrame: 0,
        },
        { label: "25 fps, 1/25", fps: fps25, timeBase: tb25, firstFrame: 0 },
        {
          label: "29.97 fps, 1001/30000",
          fps: fps2997,
          timeBase: tbNtsc,
          firstFrame: 0,
        },
        {
          label: "29.97 fps, 1/30000",
          fps: fps2997,
          timeBase: { n: 1, d: 30000 },
          firstFrame: 0,
        },
        {
          label: "29.97 fps, 1/90000",
          fps: fps2997,
          timeBase: { n: 1, d: 90000 },
          firstFrame: 3,
        },
      ];

      it.each(gridCases)(
        "$label: goes to the middle of each frame, shows its timecode, and presents it",
        ({ fps, timeBase, firstFrame }) => {
          const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
          const sim = simulateSource(fps, timeBase, frameCount, firstFrame);
          const store = createPlaybackStore();
          const video = createFakeVideo();
          attachSimulated(store, sim, video);

          for (let k = 0; k < frameCount; k++) {
            // A jump from a frame far away, in both directions.
            const from = (k * 37 + 11) % frameCount;
            if (from === k) {
              continue;
            }
            goToFrameStart(store, sim, video, from);
            requestSpy.mockClear();
            stopSpy.mockClear();
            const setsBefore = video.currentTimeSets;

            store.getState().seekToFrameIndex(k);
            expect(video.currentTimeSets).toBe(setsBefore + 1);
            // The middle of nominal frame k, from the calibrated first frame.
            expect(video.currentTime).toBeCloseTo(
              sim.startSeconds[0] + ((2 * k + 1) * fps.d) / (2 * fps.n),
              9,
            );
            expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
            // The preview shows the typed timecode at once, and a jump sounds no cue.
            expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
            expect(requestSpy).not.toHaveBeenCalled();
            expect(stopSpy).toHaveBeenCalled();
            expect(store.getState().presentedFrame).toBeNull();

            expect(settleOnTarget(store, sim, video)).toBe(k);
            expect(store.getState().seekTargetSeconds).toBeNull();
            expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          }
        },
      );

      it("does nothing for the frame on screen while paused", () => {
        const sim = simulateSource(fps2997, tbMs, 300, 2);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        goToFrameStart(store, sim, video, 40);
        const frameBefore = store.getState().presentedFrame;
        const setsBefore = video.currentTimeSets;

        store.getState().seekToFrameIndex(40);
        expect(video.currentTimeSets).toBe(setsBefore);
        expect(store.getState().presentedFrame).toBe(frameBefore);
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      /**
       * Settles on frame 40, starts playback, and lets the element play on to `position`
       * without a seek, as playback moves currentTime before the next frame callback.
       */
      function playFromFrame40To(position: (sim: SimulatedSource) => number) {
        const sim = simulateSource(fps2997, tbMs, 300, 2);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        goToFrameStart(store, sim, video, 40);
        store.getState().play();
        expect(store.getState().isPlaying).toBe(true);
        video.currentTime = position(sim);
        video.seeking = false;
        return { sim, store, video, frameBefore: store.getState().presentedFrame };
      }

      it("only pauses during playback while the element is still in the frame on screen", () => {
        const { sim, store, video, frameBefore } = playFromFrame40To(
          (source) => (source.startSeconds[40] + source.startSeconds[41]) / 2,
        );
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(40);
        const setsBefore = video.currentTimeSets;

        store.getState().seekToFrameIndex(40);
        // The edge rule of ADR 022: no seek onto the frame on screen, which could bring no frame
        // callback, so presentedFrame stays valid and the marks stay enabled.
        expect(store.getState().isPlaying).toBe(false);
        expect(video.currentTimeSets).toBe(setsBefore);
        expect(store.getState().presentedFrame).toBe(frameBefore);
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("seeks back during playback once the element has moved into the next frame", () => {
        const { sim, store, video } = playFromFrame40To(
          (source) => source.startSeconds[41] + 0.001,
        );
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(41);
        const setsBefore = video.currentTimeSets;

        store.getState().seekToFrameIndex(40);
        // Frame 40 is still the frame last reported, but the picture has moved on, so the typed
        // frame is sought: the seek stops playback and goes to the middle of frame 40.
        expect(store.getState().isPlaying).toBe(false);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(40);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps2997, 40));
        expect(settleOnTarget(store, sim, video)).toBe(40);
      });

      it("seeks to the frame behind the one on screen, also when the element is in it", () => {
        const { sim, store, video } = playFromFrame40To(
          (source) => source.startSeconds[41] + 0.001,
        );
        const setsBefore = video.currentTimeSets;

        store.getState().seekToFrameIndex(41);
        // The browser did not report frame 41, so only a seek shows it for sure.
        expect(store.getState().isPlaying).toBe(false);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(settleOnTarget(store, sim, video)).toBe(41);
      });

      it("keeps the edge rule for a relative step during playback", () => {
        const sim = simulateSource(fps2997, tbMs, 300, 2);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        goToFrameStart(store, sim, video, 0);
        store.getState().play();
        const setsAtStart = video.currentTimeSets;

        // A step back at the first frame only pauses.
        store.getState().seekNominal(-1);
        expect(store.getState().isPlaying).toBe(false);
        expect(video.currentTimeSets).toBe(setsAtStart);
      });

      it("keeps a pending exact seek to the same frame, and replaces a pending scrub seek", () => {
        const sim = simulateSource(fps25, tbMs, 250);
        const store = createPlaybackStore();
        const video = createFakeVideo({ fastSeek: true });
        attachSimulated(store, sim, video);

        // A pending exact step to frame 10 already goes to the frame.
        goToFrameStart(store, sim, video, 9);
        store.getState().seekNominal(1);
        const setsAfterStep = video.currentTimeSets;
        store.getState().seekToFrameIndex(10);
        expect(video.currentTimeSets).toBe(setsAfterStep);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps25, 10));
        expect(settleOnTarget(store, sim, video)).toBe(10);

        // A scrub seek inside frame 10 lands on a keyframe, so the same frame still needs an
        // exact seek.
        const tenMiddle = (2 * 10 + 1) / (2 * 25);
        store.getState().seekApproximate(0.41, { scrub: true });
        expect(video.fastSeek).toHaveBeenCalledTimes(1);
        const setsAfterScrub = video.currentTimeSets;
        store.getState().seekToFrameIndex(10);
        fireSeeked(store, sim.identity, video);
        expect(video.currentTimeSets).toBe(setsAfterScrub + 1);
        expect(video.currentTime).toBeCloseTo(tenMiddle, 9);
      });

      it("stops at the end of the source", () => {
        const sim = simulateSource(fps25, tbMs, 250);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        store.getState().seekToFrameIndex(10_000);
        expect(video.currentTime).toBe(10);
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(249);
      });

      it("does nothing off the grid, without a calibration, or for an index that is not a frame", () => {
        // 1/24 at 23.976 fps: one tick is almost a whole frame.
        const coarse = simulateSource(fps23976, { n: 1, d: 24 }, 240);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, coarse, video);
        store.getState().seekToFrameIndex(50);
        expect(video.currentTimeSets).toBe(0);

        const noStart = createPlaybackStore();
        const noStartVideo = createFakeVideo({ readyState: 1 });
        noStart.getState().attach({ ...sourceA, videoStartPts: null }, noStartVideo);
        expect(noStart.getState().calibrationStatus).toBe("unavailable");
        noStart.getState().seekToFrameIndex(5);
        expect(noStartVideo.currentTimeSets).toBe(0);

        const exact = simulateSource(fps25, tbMs, 250);
        const exactStore = createPlaybackStore();
        const exactVideo = createFakeVideo();
        attachSimulated(exactStore, exact, exactVideo);
        for (const index of [-1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, 2 ** 53]) {
          exactStore.getState().seekToFrameIndex(index);
        }
        expect(exactVideo.currentTimeSets).toBe(0);
      });

      it("is deferred while the calibration is open, and runs on the grid at the anchor", () => {
        const sim = simulateSource(fps2997, tbMs, 300, 2);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sim.source, video);
        video.readyState = 1;
        store.getState().syncReady(sim.identity, video);
        expect(store.getState().calibrationStatus).toBe("calibrating");

        store.getState().seekToFrameIndex(100);
        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().hasDeferredNavigation).toBe(true);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps2997, 100));

        // A step after it adds to it, one frame for each press (ADR 021).
        store.getState().seekNominal(2);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps2997, 102));

        // The first frame takes the anchor, and one seek goes to the middle of frame 102.
        store
          .getState()
          .syncPresentedFrame(sim.identity, sim.startSeconds[0], 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().hasDeferredNavigation).toBe(false);
        expect(video.currentTimeSets).toBe(1);
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(102);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps2997, 102));
        expect(settleOnTarget(store, sim, video)).toBe(102);
      });

      it("is replaced by a later seek while the calibration is open", () => {
        const sim = simulateSource(fps25, tbMs, 250);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sim.source, video);
        video.readyState = 1;
        store.getState().syncReady(sim.identity, video);

        store.getState().seekToFrameIndex(100);
        store.getState().seekToPts(String(sim.ptsTicks[30]) as Pts);
        store
          .getState()
          .syncPresentedFrame(sim.identity, sim.startSeconds[0], 1, video);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(aimed(sim.startSeconds[30]));
      });

      it("runs on the approximate path when the calibration becomes unavailable", () => {
        const sim = simulateSource(fps25, tbMs, 250);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sim.source, video);
        video.readyState = 1;
        store.getState().syncReady(sim.identity, video);

        store.getState().seekToFrameIndex(100);
        store.getState().syncPresentationUnavailable(sim.identity, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        // The first frame and 100 steps from it, on the browser timeline.
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeCloseTo(4, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(4, 9);
      });
    });
  });
});
