import { describe, expect, it, vi } from "vitest";
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { BACKEND_COMMANDS } from "@/lib/ipc";
import { speechEngineStatus } from "./client";
import { SpeechStatusError, type SpeechEngineStatus } from "./types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const STATUS: SpeechEngineStatus = {
  appleSpeech: { available: false, reason: "macosTooOld", locales: [] },
  funAsrNano: { model: "available" },
};

describe("speechEngineStatus", () => {
  it("invokes the command with refresh and returns the validated answer", async () => {
    const invoke = vi.fn().mockResolvedValue(STATUS);
    expect(await speechEngineStatus(true, { invoke })).toEqual(STATUS);
    expect(invoke).toHaveBeenCalledWith(BACKEND_COMMANDS.SPEECH_ENGINE_STATUS, {
      refresh: true,
    });
    expect(BACKEND_COMMANDS.SPEECH_ENGINE_STATUS).toBe("speech_engine_status");

    await speechEngineStatus(false, { invoke });
    expect(invoke).toHaveBeenLastCalledWith("speech_engine_status", { refresh: false });
  });

  it("uses the Tauri invoke by default", async () => {
    vi.mocked(tauriInvoke).mockResolvedValueOnce(STATUS);
    expect(await speechEngineStatus(false)).toEqual(STATUS);
    expect(tauriInvoke).toHaveBeenCalledWith("speech_engine_status", {
      refresh: false,
    });
  });

  it("throws the code of a rejection", async () => {
    const invoke = vi.fn().mockRejectedValue({ code: "unsupportedTarget" });
    const error: unknown = await speechEngineStatus(false, { invoke }).catch(
      (thrown: unknown) => thrown,
    );
    expect(error).toBeInstanceOf(SpeechStatusError);
    expect((error as SpeechStatusError).code).toBe("unsupportedTarget");
  });

  it("throws unknown for a malformed answer", async () => {
    const invoke = vi.fn().mockResolvedValue({ appleSpeech: null });
    const error: unknown = await speechEngineStatus(false, { invoke }).catch(
      (thrown: unknown) => thrown,
    );
    expect(error).toBeInstanceOf(SpeechStatusError);
    expect((error as SpeechStatusError).code).toBe("unknown");
    expect((error as SpeechStatusError).detail).toBe("malformed speech engine status");
  });
});
