/**
 * Test support for a rule that differs by platform: a real user agent of each platform, and
 * whether the platform recognizes speech (ADR 085, ADR 092).
 */

/** One platform of a test. */
export interface TestPlatform {
  /** The name of the platform in the title of a test. */
  readonly name: string;
  readonly userAgent: string;
  readonly recognizesSpeech: boolean;
}

export const TEST_MACOS: TestPlatform = {
  name: "macOS",
  userAgent:
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)",
  recognizesSpeech: true,
};

export const TEST_WINDOWS: TestPlatform = {
  name: "Windows",
  userAgent:
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36 Edg/124.0.0.0",
  recognizesSpeech: true,
};

/** A platform that is not macOS and not Windows. */
export const TEST_LINUX: TestPlatform = {
  name: "Linux",
  userAgent:
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15",
  recognizesSpeech: false,
};

export const TEST_PLATFORMS: readonly TestPlatform[] = [
  TEST_MACOS,
  TEST_WINDOWS,
  TEST_LINUX,
];
