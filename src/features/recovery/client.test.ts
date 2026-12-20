import { describe, expect, it, vi } from "vitest";
import { BACKEND_COMMANDS } from "@/lib/ipc";
import { startRecovery } from "./client";
import { RecoveryCommandError } from "./types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

describe("recovery client", () => {
  it("names the start command as the Rust registration does", () => {
    expect(BACKEND_COMMANDS.START_RECOVERY).toBe("start_recovery");
  });

  it("starts the recovery with no argument and answers the token", async () => {
    const invoke = vi.fn().mockResolvedValue({ token: "3" });
    await expect(startRecovery({ invoke })).resolves.toEqual({ token: "3" });
    expect(invoke).toHaveBeenCalledWith("start_recovery");
  });

  it("throws a RecoveryCommandError when the start fails", async () => {
    const rejected = vi.fn().mockRejectedValue("not allowed");
    const promise = startRecovery({ invoke: rejected });
    await expect(promise).rejects.toBeInstanceOf(RecoveryCommandError);
    await expect(promise).rejects.toMatchObject({
      code: "unknown",
      detail: "not allowed",
    });

    const malformed = vi.fn().mockResolvedValue({ token: 3 });
    await expect(startRecovery({ invoke: malformed })).rejects.toMatchObject({
      code: "unknown",
    });
  });
});
