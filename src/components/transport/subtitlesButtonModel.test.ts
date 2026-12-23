import { describe, expect, it } from "vitest";
import { isSpeechPlatformUserAgent } from "@/lib/platform";
import { TEST_LINUX, TEST_MACOS, TEST_WINDOWS } from "@/lib/platformTestSupport";
import { presentSubtitlesButton } from "./subtitlesButtonModel";

describe("presentSubtitlesButton (ADR 091)", () => {
  it.each([TEST_MACOS, TEST_WINDOWS])(
    "is enabled on $name while a video has a subtitle",
    ({ userAgent }) => {
      expect(presentSubtitlesButton(isSpeechPlatformUserAgent(userAgent), 1)).toEqual({
        shown: true,
        enabled: true,
        reasonKey: null,
      });
    },
  );

  it.each([TEST_MACOS, TEST_WINDOWS])(
    "says how to get subtitles on $name while no video has one",
    ({ userAgent }) => {
      expect(presentSubtitlesButton(isSpeechPlatformUserAgent(userAgent), 0)).toEqual({
        shown: true,
        enabled: false,
        reasonKey: "transport.subtitlesButton.noSubtitles",
      });
    },
  );

  it("does not show on another platform (ADR 092)", () => {
    const recognizesSpeech = isSpeechPlatformUserAgent(TEST_LINUX.userAgent);
    expect(presentSubtitlesButton(recognizesSpeech, 1)).toMatchObject({
      shown: false,
      enabled: false,
    });
  });
});
