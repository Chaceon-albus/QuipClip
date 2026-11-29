import { afterEach, describe, expect, it, vi } from "vitest";
import { clearScrubCue, scrubCue, setScrubCue } from "./cue";
import { scrubAudioController } from "./scrubAudio";

describe("the scrub cue router (ADR 019, ADR 046)", () => {
  afterEach(() => {
    setScrubCue(null);
    vi.restoreAllMocks();
    // The element cue forgets a request that it kept with no element (ADR 078).
    scrubAudioController.stop();
  });

  function fakeCue() {
    return { request: vi.fn(), stop: vi.fn() };
  }

  it("sends the requests to the element cue while no other cue is set", () => {
    const request = vi
      .spyOn(scrubAudioController, "request")
      .mockImplementation(() => {});
    const stop = vi.spyOn(scrubAudioController, "stop").mockImplementation(() => {});

    scrubCue.request(2.04, 1);
    scrubCue.request(3, 1, "drag");
    scrubCue.stop();

    expect(request.mock.calls).toEqual([
      [2.04, 1],
      [3, 1, "drag"],
    ]);
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("sends the requests to the cue of the open source, and stops the element cue", () => {
    const request = vi
      .spyOn(scrubAudioController, "request")
      .mockImplementation(() => {});
    const stop = vi.spyOn(scrubAudioController, "stop").mockImplementation(() => {});
    const cue = fakeCue();

    setScrubCue(cue);
    expect(stop).toHaveBeenCalledTimes(1);

    scrubCue.request(5, -1, "step");
    scrubCue.stop();
    expect(cue.request).toHaveBeenCalledWith(5, -1, "step");
    expect(cue.stop).toHaveBeenCalledTimes(1);
    expect(request).not.toHaveBeenCalled();
  });

  it("stops the cue of the source when the element cue comes back", () => {
    const request = vi
      .spyOn(scrubAudioController, "request")
      .mockImplementation(() => {});
    vi.spyOn(scrubAudioController, "stop").mockImplementation(() => {});
    const cue = fakeCue();
    setScrubCue(cue);

    setScrubCue(null);
    expect(cue.stop).toHaveBeenCalledTimes(1);
    scrubCue.request(1, 1);
    expect(request).toHaveBeenCalledWith(1, 1);
    expect(cue.request).not.toHaveBeenCalled();
  });

  it("stops the cue that sounded when another cue replaces it", () => {
    vi.spyOn(scrubAudioController, "stop").mockImplementation(() => {});
    const first = fakeCue();
    const second = fakeCue();
    setScrubCue(first);

    setScrubCue(second);
    expect(first.stop).toHaveBeenCalledTimes(1);
    scrubCue.request(1, 1);
    expect(second.request).toHaveBeenCalledTimes(1);
    expect(first.request).not.toHaveBeenCalled();
  });

  it("does nothing when the same cue is set again", () => {
    vi.spyOn(scrubAudioController, "stop").mockImplementation(() => {});
    const cue = fakeCue();
    setScrubCue(cue);

    setScrubCue(cue);
    expect(cue.stop).not.toHaveBeenCalled();
  });

  it("clears a cue only while it is the cue of the open source (ADR 062)", () => {
    const request = vi
      .spyOn(scrubAudioController, "request")
      .mockImplementation(() => {});
    vi.spyOn(scrubAudioController, "stop").mockImplementation(() => {});
    const native = fakeCue();
    const next = fakeCue();
    setScrubCue(native);
    setScrubCue(next);

    // The owner of the native source releases its cue after the next source installed its own.
    clearScrubCue(native);
    scrubCue.request(1, 1);
    expect(next.request).toHaveBeenCalledWith(1, 1);
    expect(next.stop).not.toHaveBeenCalled();

    clearScrubCue(next);
    expect(next.stop).toHaveBeenCalledTimes(1);
    scrubCue.request(2, 1);
    expect(request).toHaveBeenCalledWith(2, 1);
  });

  it("hands a request that the element cue keeps to the cue that it installs (ADR 078)", () => {
    // The element cue has no element, so it keeps the request of the step.
    scrubCue.request(4.2, 1);
    const cue = fakeCue();
    setScrubCue(cue);
    expect(cue.request).toHaveBeenCalledWith(4.2, 1, "step");
    // The request goes once.
    setScrubCue(null);
    const next = fakeCue();
    setScrubCue(next);
    expect(next.request).not.toHaveBeenCalled();
  });

  it("hands nothing after a stop", () => {
    scrubCue.request(4.2, 1);
    scrubCue.stop();
    const cue = fakeCue();
    setScrubCue(cue);
    expect(cue.request).not.toHaveBeenCalled();
  });
});
