# Local checks

This file defines the checks before a commit (ADR 113). Select by effect, including
what tests read across the frontend and backend. Combine the applicable checks.
Run all frontend and Rust checks for shared contracts, build or dependency changes,
changes across both sides, or uncertain impact. Add checks for the specific behavior
at risk.

## Documents and agent instructions

Check the changed links, examples and instructions against their targets. Check
translations against the source and ADRs against the architecture index. For a skill,
check its metadata, references and selection on representative tasks.

For documents that Prettier covers, run `pnpm exec prettier --check <paths>` from
the root. Prettier ignores `.agents/` and `.claude/`. Inspect those changes directly.
A change limited to documentation or instructions needs no application build or
test suite.

## Frontend

Run from the repository root.

```bash
pnpm format:check
pnpm lint && pnpm typecheck && pnpm build && pnpm test
```

Some frontend tests read Rust source or Tauri configuration directly. For example,
`src/lib/ipc.test.ts` checks registered commands.

## Rust

Run in `src-tauri/`.

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Some Rust tests include frontend files. For example, `window_border.rs` reads
`src/styles/globals.css`. Changes to shared fixtures also need both suites.

## Failures

Fix formatting only in the unit. For Prettier, use `pnpm exec prettier --write <paths>`
on files that contain no unrelated edits. Repeat the affected checks. If a required
check cannot pass, report the failure and leave the unit uncommitted.
