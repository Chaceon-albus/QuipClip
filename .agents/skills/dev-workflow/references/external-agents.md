# Run another agent tool on request

Use only the tool and scope the user requested (ADR 033). Without an explicit
scope, the request covers one task. Use the requested model. If the user did not
specify a model, use the newest one the tool offers. If there are several families
and the user did not select one, ask which family to use.
For `agy`, list the available models with `agy models`.

Give the tool the task, acceptance criteria, relevant decisions, known paths and
repository constraints. For a review or analysis, require a read-only result. For
edits, record the initial state of the affected files and restrict changes to the
unit. Reserve ADRs, `docs/architecture.md` and commits for the main agent. Exclude
private files.

For an authorized edit, the basic invocations are shown below. Select the agreed
model explicitly if the default differs.

```bash
agy -p "<brief>" --model "<model-id>" --mode accept-edits
codex exec "<brief>"
claude -p "<brief>" --permission-mode acceptEdits
```

Check the exit status and the requested result. A missing command, a nonzero exit
or a missing deliverable means the run failed. Compare requested edits with the
initial state, including new files. An already dirty worktree proves nothing about
the run. For a review, check the report even when it finds no faults.

Report a failure and inspect any partial work. Complete the authorized task under
the usual review rules. A writer cannot replace an independent reviewer.
