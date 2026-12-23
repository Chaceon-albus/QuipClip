import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

/** The `src` directory, which the `@/` alias names. */
const SOURCE_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

/** Resolves an import specifier of `from` to a source file, or null for a package. */
function resolveImport(from: string, specifier: string): string | null {
  let base: string;
  if (specifier.startsWith("@/")) {
    base = join(SOURCE_ROOT, specifier.slice(2));
  } else if (specifier.startsWith(".")) {
    base = resolve(dirname(from), specifier);
  } else {
    return null;
  }
  for (const candidate of [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    join(base, "index.ts"),
    join(base, "index.tsx"),
  ]) {
    if (existsSync(candidate) && /\.tsx?$/.test(candidate)) {
      return candidate;
    }
  }
  return null;
}

/**
 * Every source module that `entry` reaches through its imports, type imports included, so the
 * set is larger than what runs and a test on it errs on the safe side.
 */
function reachableModules(entry: string): Set<string> {
  const seen = new Set<string>();
  const queue = [entry];
  while (queue.length > 0) {
    const file = queue.pop()!;
    if (seen.has(file)) {
      continue;
    }
    seen.add(file);
    const source = readFileSync(file, "utf8");
    for (const match of source.matchAll(/(?:from|import)\s+"([^"]+)"/g)) {
      const target = resolveImport(file, match[1]);
      if (target !== null && !seen.has(target)) {
        queue.push(target);
      }
    }
  }
  return seen;
}

describe("SubtitlesWindowRoot", () => {
  const reached = reachableModules(
    join(SOURCE_ROOT, "components/subtitles/SubtitlesWindowRoot.tsx"),
  );
  // On Windows the walk gives paths with backslashes. The module names below use slashes.
  const relative = Array.from(reached, (file) =>
    file
      .slice(SOURCE_ROOT.length + 1)
      .split(sep)
      .join("/"),
  );

  it("reaches the list, the preferences and the messages of the window", () => {
    // Guards the walk itself: a walk that resolved nothing would pass every test below.
    for (const module of [
      "components/subtitles/SubtitleList.tsx",
      "features/settings/preferenceSync.ts",
      "features/speech/subtitlesWindow/client.ts",
    ]) {
      expect(relative, module).toContain(module);
    }
  });

  // The main window owns the subtitles, the playback and the timeline (ADR 091). A copy of one of
  // its stores in this page would have another state. A quit listener could answer the quit
  // question of the main window (ADR 027).
  it("reaches the editor only through the key table and the labels of its keys", () => {
    const layout = relative.filter((module) => module.startsWith("components/layout/"));
    expect(layout.sort()).toEqual([
      "components/layout/contextMenuPolicy.ts",
      "components/layout/shortcutBindings.ts",
      "components/layout/shortcutLabels.ts",
      "components/layout/useContextMenuPolicy.ts",
    ]);
    const features = new Set(
      relative
        .filter((module) => module.startsWith("features/"))
        .map((module) => module.split("/")[1]),
    );
    expect([...features].sort()).toEqual(["settings", "speech"]);
  });

  it("reads no settings file and starts no capability probe", () => {
    expect(relative).not.toContain("features/settings/store.ts");
    expect(relative).not.toContain("features/settings/index.ts");
    expect(relative.filter((module) => module.includes("ffmpeg"))).toEqual([]);
  });
});
