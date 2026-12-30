# 033. The main agent writes the code, and another tool runs only on request

- Status: Accepted
- Date: 2026-09-24
- Deciders: capric98
- Supersedes: ADR 008
- Amends: ADR 009, ADR 011
- Amended by: ADR 113

## Context

ADR 008 split the work across agent tools. The main agent orchestrated and wrote no
feature code. `agy` with Gemini wrote the frontend. A Claude Opus subagent wrote the Rust.
The user could name `codex` or `claude` for a task. ADR 011 added a Gemini language review
through `agy` before each catalog commit.

On 2026-09-24 the user withdrew that working method. A task no longer requires `agy` for
the frontend, and the main agent no longer only orchestrates. Another agent tool, such as
`agy` or `codex`, runs only when the user asks for it.

This record retained the independent review, the Opus tier and the gate from ADR 008.
ADR 113 later changed the scope of review and local checks.

An agent that reviews its own work finds fewer faults than a second agent. The first agent
already accepted every choice it made. That reason for the independent review still
holds.

## Decision

**The main agent writes the code.** The main agent is the agent that the user talks to. It
writes the frontend and the Rust backend in the same way. It also owns the ADRs,
`docs/architecture.md`, the verification gate, and every commit.

The main agent can give a unit to a subagent of its own tool. One example is two units
that touch different files: two subagents can write them at the same time, each in its own
worktree. A subagent never writes an ADR, and it never runs `git commit`.

**Another agent tool runs only on request.** Do not run a different agent tool, such as
`agy` or `codex`, unless the user asks for it. The request has the scope that the user
gives it. When the user gives no scope, the request covers one task. When the user asks
for a tool:

- Run the model that the user names. When the user names no model, run the newest model
  that the tool offers. When the tool offers more than one model family, ask the user
  which family to run.
- Check the result against the requested task. A read-only review can succeed without
  edits. For a requested edit, compare the work before and after the run.
- If the tool fails, tell the user. The main agent completes the task within the
  scope that the user authorized.

**The model tier.** A Claude subagent runs the newest Claude Opus model. A writer runs at
medium reasoning. A reviewer starts at high reasoning. The user compared two candidates.
The newest Claude Opus model at medium reasoning gives better results than the newest
Claude Sonnet model at maximum reasoning. It also costs less.

A document names a family and a reasoning level. It never names a version, because a
vendor publishes a new version every few months and a pinned version goes stale. The
commit trailer is the one exception. A trailer records what ran, so it names the exact
model. See ADR 009.

**The review.** An agent that did not write any part of the unit reviews it against
the acceptance criteria and the relevant ADRs. Only mechanical edits to documentation
can omit this review (ADR 113). For a catalog change, the reviewer also checks both
languages (ADR 011).

The main agent checks each blocking finding. Correct a confirmed fault. If the evidence
contradicts a finding, explain why. Investigate a disputed finding before the commit.

**The gate.** The `dev-workflow` skill defines the local checks in one place. Four
copies of the gate once disagreed about `cargo test`. ADR 113 replaces the fixed gate
with checks for the affected areas. CI still checks both platforms.

## Consequences

- The frontend and the Rust backend use the same rules for authors and reviewers.
- The user controls when another agent tool runs.
- Independent review costs at least one extra agent run per reviewed unit.
- A skill gives the steps. The ADRs record the decisions behind them.
