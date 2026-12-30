# 113. Load agent instructions by task

- Status: Accepted
- Date: 2026-12-30
- Deciders: capric98
- Amends: ADR 001, ADR 009, ADR 011, ADR 033

## Context

Every task receives the directory list and the commands in `AGENTS.md`. A reviewer also
receives instructions for commits and external tools. Most tasks need neither procedure.
The two language skills together contain about 49 kB of instructions.

A spelling correction can require a Rust build. The old rules can also separate a
decision from the code and tests that implement it.

## Decision

Keep the product constraints, safety rules and skill selection in `AGENTS.md`.
The agent chooses how to investigate and implement a change within those limits.
Use the repository and the architecture index to find the files and decisions that apply.

- Use `dev-workflow` for changes and reviews. Read its procedures for external tools,
  verification and commits only when the task needs them.
- Use `architecture-decisions` to record a decision that constrains future work.
  A fix that implements an existing decision needs no new record.
- Use `asd-ste100` only to write or revise ADR prose.
- Use `controlled-technical-chinese` only to write or translate prose in `README.zh-CN.md`.
  Mechanical edits such as link repairs and typo fixes need neither language skill.

Keep one logical change in each commit (ADR 009). Keep independent review for all changes
except mechanical edits to documentation. Resolve disputed findings with evidence.
Select local checks by the impact of the change (ADR 033). The verification reference
in `dev-workflow` defines the checks.

Until the skills implement this decision, follow the existing procedures in
`AGENTS.md` and `dev-workflow`.

## Consequences

A catalog change still needs a bilingual review (ADR 011). Reading an ADR to check a
constraint does not load a language skill. The main agent can verify a change to prose
without a build.

A local check can miss an effect outside the area that the agent selected. Run all
checks if the impact is unclear. CI still runs the full checks on Windows and macOS.
