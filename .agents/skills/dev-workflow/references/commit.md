# Commit one logical change

Check `git status --porcelain` and inspect both the staged and unstaged diffs.
Stage only the unit by named paths or selected hunks. Inspect the exact diff to
commit, including new files. Use `git diff --cached --check` for the staged unit or
`git diff HEAD --check -- <paths>` for whole files. Never include `.agents/private/`.

Leave unrelated work and its staging state intact. If unrelated paths are already
staged, `git commit --only -- <paths>` can isolate whole files. It takes **all**
working tree changes in the named files. Never use it for a partially staged file.
For overlapping edits, preserve the user's staged and unstaged hunks relative to
the new commit. If you cannot isolate the unit safely, leave the commit pending
and report the overlap.

Use a Conventional Commit on the current branch (ADR 009). Give the subject an
imperative verb, lower case, no final period and at most 72 characters. Use a scope
that fits the change, such as `speech`, `timeline` or `agents`. Explain why in the
body unless the subject suffices. Wrap the body at 72 columns.

Include only applicable footers.

- `Refs: ADR-009, ADR-113` for decisions the change implements, revises or replaces.
  Substitute the actual numbers.
- `BREAKING CHANGE: <impact>` for a project file schema or Tauri command surface change.
- `Assisted-By: <tool>/<model-id>` when a subagent or another tool wrote the change.
- `Reviewed-By: <tool>/<model-id>` for the independent reviewer.
- `Co-Authored-By: <name> <email>` only for an actual co-author with a known identity.

Use actual model IDs including versions when available. Never guess an identity.
Check the resulting commit and both remaining diffs against the initial state.
Never amend or push.
