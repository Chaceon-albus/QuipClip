---
name: dev-workflow
description: Implement, review, verify or commit a QuipClip change. Use for code, configuration and documentation edits or a diff review.
---

# QuipClip development workflow

For a review alone, use the review criteria below and report findings. Do not edit,
start a second review or commit. For changes, work in units that a maintainer can
understand and revert independently. A unit may include its tests, documentation
and ADR (ADR 009).

## Write

The main agent writes the change. It can delegate independent work to a subagent of
the same tool. Give the writer the scope, known paths, relevant ADR constraints and
acceptance criteria. Let it locate other files within scope. Require a reason for new
dependencies. Keep private files, ADRs, `docs/architecture.md` and commits with the
main agent. For a Claude subagent that writes code, use the newest Opus at medium
reasoning (ADR 033).

Only if the user requests another agent tool, read
[external-agents.md](references/external-agents.md) before running it.

## Review

Before committing, have a subagent that wrote none of the change review the diff at
high reasoning. Only mechanical documentation edits such as typo or link repairs
can skip this review. For Claude, use the newest Opus. Consider `xhigh` for timing,
playback, export, FFmpeg process control or shared contracts.

Give the reviewer the full unit, including new files, relevant ADRs and acceptance
criteria. Ask for specific faults with evidence, marked BLOCKING or NON-BLOCKING.
For each changed catalog key, include both messages, placeholder meanings and UI
context. Check both languages (ADR 011).

The main agent checks each finding. Fix confirmed blockers. Explain rejected blockers
with evidence. Investigate disagreements before committing. Request another review
if a fix introduces new risk.

## Finish

The main agent selects and runs [the checks](references/verification.md) for the
final change. Once the unit is complete, the required review has no unresolved
blockers and the checks pass, follow [the commit procedure](references/commit.md).
