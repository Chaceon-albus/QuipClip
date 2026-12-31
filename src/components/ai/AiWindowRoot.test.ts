import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

/** The `src` directory, which the `@/` alias names. */
const SOURCE_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

/** Resolves an import specifier of `from` to a source file, or null for a package. */
function resolveImport(from: string, specifier: string): string | null {
  const base = specifier.startsWith("@/")
    ? join(SOURCE_ROOT, specifier.slice(2))
    : specifier.startsWith(".")
      ? resolve(dirname(from), specifier)
      : null;
  if (base === null) {
    return null;
  }
  const candidates = [base, `${base}.ts`, `${base}.tsx`, join(base, "index.ts")];
  return candidates.find((file) => /\.tsx?$/.test(file) && existsSync(file)) ?? null;
}

/** The names of the source modules that `entry` reaches through its imports, with slashes. */
function reachableModules(entry: string): string[] {
  const seen = new Set<string>([join(SOURCE_ROOT, entry)]);
  // A set gives the entries that the loop adds too.
  for (const file of seen) {
    const source = readFileSync(file, "utf8");
    for (const match of source.matchAll(/(?:from|import)\s+"([^"]+)"/g)) {
      const target = resolveImport(file, match[1]);
      if (target !== null) {
        seen.add(target);
      }
    }
  }
  return Array.from(seen, (file) =>
    file
      .slice(SOURCE_ROOT.length + 1)
      .split(sep)
      .join("/"),
  );
}

describe("AiWindowRoot", () => {
  const reached = reachableModules("components/ai/AiWindowRoot.tsx");

  it("reaches the view, the preferences and the client of the server", () => {
    // Guards the walk itself: a walk that resolved nothing would pass every test below.
    for (const module of [
      "components/ai/AiWindowView.tsx",
      "features/settings/preferenceSync.ts",
      "features/mcp/client.ts",
    ]) {
      expect(reached, module).toContain(module);
    }
  });

  it("reaches no store of the editor", () => {
    // The main window owns the media, the timeline and the quit decision (ADR 027). A copy of one
    // of its stores in this page would have another state.
    const features = new Set(
      reached
        .filter((module) => module.startsWith("features/"))
        .map((module) => module.split("/")[1]),
    );
    for (const feature of features) {
      expect(["mcp", "settings", "speech"]).toContain(feature);
    }
    for (const module of [
      "features/settings/store.ts",
      "components/layout/useKeyboardShortcuts.ts",
      "components/layout/useQuitGuard.ts",
    ]) {
      expect(reached).not.toContain(module);
    }
  });
});
