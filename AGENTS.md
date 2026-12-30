# QuipClip

QuipClip edits video or audio on Windows and macOS. A project uses one kind of media
(ADR 109). Clips play in sequence on one track (ADR 052). Preserve source timestamps
and half-open edit ranges. Export with an external `ffmpeg`. Never bundle it.

Use pnpm, React and strict TypeScript 6.0 in `src/`, and Tauri v2 with Rust in
`src-tauri/`. Choose the investigation, tools, implementation and extra checks that
fit the task within these constraints.

## What to read

- For changes or diff reviews, use `dev-workflow` in `.agents/skills/`. The main agent
  owns verification and commits. Before committing, get a separate agent's review
  at high reasoning unless the change is a mechanical edit to documentation.
- Before changing timing, preview, export or the FFmpeg lifecycle, search the decision
  index in `docs/architecture.md`. Read the relevant ADRs and their amendments.
- Use `architecture-decisions` for decisions that constrain future work and for
  revisions to ADR prose. Only the main agent writes ADRs and `docs/architecture.md`.

## Language

Write comments and documents in English except for `README.zh-CN.md`. Keep that
translation in the same commit as changes to `README.md` unless the fix applies only
to English. The English README may link to it once as `简体中文`.

Limit the language skills to these tasks, even if their descriptions are broader.

- `asd-ste100` only when writing or revising ADR prose.
- `controlled-technical-chinese` only when writing or translating `README.zh-CN.md`.

Skip both for mechanical edits, reading, reviews, UI strings and chat.

## Boundaries

- Run another agent tool only at the user's request. Keep model versions out of
  documents. Commit trailers record actual runs (ADR 033).
- Preserve unrelated work, including staged changes. Stage by name. Never use
  `git add -A` or `git commit -a`. Commit each verified logical change to the current
  branch (ADR 009). Never push, rebase, amend or force changes to history.
  Never create, switch or delete branches.
- Never commit files under `.agents/private/` or name that directory in shipped
  files. Remove only the intermediate files you created there.
