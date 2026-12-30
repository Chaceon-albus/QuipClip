# 032. Keep the frontend in one chunk, and warn above a size limit

- Status: Accepted
- Date: 2026-09-24
- Deciders: capric98
- Amended by: ADR 038, ADR 114

## Context

`pnpm build` makes one JavaScript entry chunk. On 2026-09-24 that chunk was 866 kB after
minification. About 413 kB of it is application code and about 423 kB is dependencies. The
largest dependency is `react-dom`, at about 174 kB. No dependency is larger than expected.

Vite warns when a chunk is larger than 500 kB. That default is a web heuristic. A browser
downloads each chunk over a network, so a large chunk delays the first paint.

QuipClip does not download its frontend. Tauri serves `dist/` to the system web view from
the application bundle, through its own protocol (ADR 001). Each release replaces all of
`dist/`, so a browser cache of a vendor chunk never helps.

Vite gives three ways to remove the warning:

- **Dynamic `import()`** of the parts that open on request, such as the export and settings
  dialogs. This defers the parse of that code. On a chunk of this size, the saving is
  probably tens of milliseconds. Each deferred part needs a `Suspense` state, and it opens
  after a short delay the first time.
- **Rolldown `codeSplitting` groups**, for example one chunk for the dependencies. This puts
  the same code in more files. It helps only a browser cache.
- **`build.chunkSizeWarningLimit`**, which moves the threshold of the warning.

## Decision

Keep the frontend in one entry chunk. ADR 114 sets the warning threshold for this chunk.

## History

On 2026-09-24 we set the limit to 1200 kB, about 40 percent above the entry size.
The warning helped us check for unexpected imports, such as a complete icon set.

On 2026-10-02 the Settings window started to use the same chunk. The window label
selects the React root (ADR 038).

On 2026-11-26 the Export Order dialog (ADR 066) increased the entry size from
1,199 kB to 1,216 kB. Vite warned again. We raised the threshold to 1700 kB after
we measured the code with the source map.

- Application code accounted for about 720 kB. The largest parts were the timeline
  components (103 kB), Settings components (85 kB), message catalogs (80 kB) and
  layout components (78 kB).
- Dependencies accounted for about 494 kB. The largest were `react-dom` (207 kB)
  and `i18next` (50 kB).

In two months the application code grew by about 307 kB, and the dependencies by about 71 kB.
We found no unexpected imports. We kept one chunk and used the same margin of about
40 percent.

On 2026-12-30 ADR 114 replaced the percentage rule with a fixed threshold.

## Consequences

- Each window loads the same JavaScript, including code that only other windows use.
- The frontend has no lazy loading and no `Suspense` states for the dialogs.
