import { describe, expect, it } from "vitest";
import { AUDIO_FILE_EXTENSIONS, VIDEO_FILE_EXTENSIONS } from "@/features/media";
import { formatSupportedFormats } from "./previewEmptyState";

describe("formatSupportedFormats", () => {
  it("writes each extension in capitals and joins them with a middle dot", () => {
    expect(formatSupportedFormats(["mp4", "mov", "mkv"])).toBe("MP4 · MOV · MKV");
  });

  it("uses the mixed-case name of WebM", () => {
    expect(formatSupportedFormats(["webm"])).toBe("WebM");
    expect(formatSupportedFormats(["WEBM"])).toBe("WebM");
  });

  it("keeps the order of the input", () => {
    expect(formatSupportedFormats(["ts", "avi"])).toBe("TS · AVI");
  });

  it("returns an empty string for no extensions", () => {
    expect(formatSupportedFormats([])).toBe("");
  });

  it("shows a format with two extensions once", () => {
    expect(formatSupportedFormats(["aiff", "opus", "aif"])).toBe("AIFF · Opus");
  });

  it("lists every extension the file dialog accepts", () => {
    const line = formatSupportedFormats(VIDEO_FILE_EXTENSIONS);
    expect(line.split(" · ")).toHaveLength(VIDEO_FILE_EXTENSIONS.length);
    expect(line.startsWith("MP4 · MOV · MKV · WebM")).toBe(true);
    // AIFF has two extensions.
    expect(formatSupportedFormats(AUDIO_FILE_EXTENSIONS).split(" · ")).toHaveLength(
      AUDIO_FILE_EXTENSIONS.length - 1,
    );
  });
});
