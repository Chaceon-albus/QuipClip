# 009. Commit each logical change, and never push

- Status: Accepted
- Date: 2026-08-29
- Deciders: capric98
- Amended by: ADR 033, ADR 113

## Context

An agent can produce a large diff in one turn. If that diff lands as one commit, the
history records "add the editor" and nothing more. Nobody can then read the history to
learn why a choice was made, and nobody can revert one part of it.

The user asked for a trackable history. Commit each finished unit as the work goes. Do not
batch many changes into one commit.

## Decision

**One unit is one logical change.** A reviewer must be able to understand the change
and a maintainer must be able to revert it independently. A unit can include an ADR,
its implementation across several modules, tests and documentation. Separate unrelated
refactors, renames, dependency updates and generated files.

Commit each unit as soon as all four conditions hold (ADR 113).

1. The unit is complete and works on its own.
2. The required review is complete. No blocking finding remains unresolved (ADR 033).
3. The checks that `dev-workflow` requires for this unit passed.
4. The commit contains only the changes in this unit. Preserve unrelated changes,
   including changes that the user already staged.

**Message and attribution.** Use Conventional Commits. Choose a scope that describes
the change. The scopes in `dev-workflow` are examples. State why the change matters.
Reference the decisions that the change implements, amends or replaces. Include a
`BREAKING CHANGE:` footer for changes to the project file schema (ADR 010) or the
Tauri command surface.

Record the actual reviewer when a review took place. Credit a writing subagent or an
external tool only if it contributed to the change. Never invent a model, a name or
an email address. The commit procedure in `dev-workflow` gives the format.

**Hard limits.**

- Never push. `git push` needs a direct instruction from the user, every time.
- Never create, switch, rebase, or delete a branch. Commit to the current branch. The user
  owns branching.
- Never amend and never force anything that is already committed.
- Never run `git add -A` and never run `git commit -a`. Stage the paths by name.
- Never commit a file under `.agents/private/`. Check `git status --porcelain` first.

This ADR documents the rules. The reviewing agent checks them. The repository installs no
`commitlint` and no git hook, because a hook would also police the commits the user writes
by hand.

## Consequences

- `git log --oneline` reads as a narrative of the work.
- `git revert` can remove one change with its tests and documentation.
- Independent review costs an extra agent run for each unit that requires review.
- The history stays local until the user pushes it. An agent never publishes anything.
