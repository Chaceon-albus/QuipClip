# 114. Keep the Vite chunk warning threshold at 4096 kB

- Status: Accepted
- Date: 2026-12-30
- Deciders: capric98
- Amends: ADR 032

## Context

ADR 032 set the warning threshold about 40 percent above the size of the entry
chunk. On 2026-12-30 the chunk was 1648 kB, close to the 1700 kB threshold.
New application code accounted for almost all the growth since November.

Tauri serves the frontend locally. Each web view still processes the JavaScript.
We compared one shared entry with separate entries for the three windows in
WKWebView on macOS. We measured the time from document start to the first element
that React inserted into the root. The test simulated the Tauri interface.

We measured 15 runs per window for each configuration after warmup. Separate entries
reduced the median time by 11 ms for Settings and 14 ms for Subtitles. The median
for the main window decreased by only 1 ms. These results do not justify a change
to the entry points.

## Decision

Keep one entry chunk for all windows (ADR 032). Set `build.chunkSizeWarningLimit`
in `vite.config.ts` to a fixed 4096 kB. This replaces the percentage rule.
We chose 4096 kB to allow routine growth without repeated changes to the configuration.
The warning calls attention to unusually large chunks. If Vite warns, investigate
what grew before reconsidering the threshold or the entry points.

## Consequences

Vite checks the size of each minified chunk before gzip compression. The threshold
changes only the warning. An unexpected import can remain below the threshold.
The size limit does not predict startup time.
