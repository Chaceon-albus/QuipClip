import { describe, expect, it } from "vitest";
import { presentSubtitlesButton } from "./subtitlesButtonModel";

describe("presentSubtitlesButton (ADR 091)", () => {
  it("is enabled on macOS while a video has a subtitle", () => {
    expect(presentSubtitlesButton(true, 1)).toEqual({
      shown: true,
      enabled: true,
      reasonKey: null,
    });
  });

  it("says how to get subtitles while no video has one", () => {
    expect(presentSubtitlesButton(true, 0)).toEqual({
      shown: true,
      enabled: false,
      reasonKey: "transport.subtitlesButton.noSubtitles",
    });
  });

  it("does not show on the other platforms", () => {
    expect(presentSubtitlesButton(false, 1)).toMatchObject({
      shown: false,
      enabled: false,
    });
  });
});
