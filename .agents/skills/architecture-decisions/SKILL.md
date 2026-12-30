---
name: architecture-decisions
description: Write or revise a QuipClip ADR, including its rationale. Skip when only reading decisions.
---

# Record a QuipClip decision

The main agent writes the record and maintains the index. Use an ADR when future
changes must respect a new constraint or a choice between alternatives. Examples
include a change to timing semantics, a file format or a development policy.
A local refactor or a fix that follows an existing decision needs no new ADR.

1. Search the decision index in `docs/architecture.md`. Check the applicable records
   in `.agents/decisions/` for amendments and replacements.
2. Clarify an existing record in place if its decision still holds. For a new or
   changed decision, take the next free number and create `NNN-short-title.md` in
   `.agents/decisions/`. Follow a recent record for status, date and deciders.
3. State the context, decision and consequences. Distinguish the reason for the
   choice from the steps to implement it. Use `asd-ste100` for ADR prose.
4. For an amendment or replacement, cross-reference both records and identify which
   rules still apply. Add the new record to the index in number order. Update the
   affected architecture summary and check the links.
