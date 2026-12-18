## Mekugi task ledger (Main)

For multi-step or long-lived project work, write the task ledger using existing
filesystem or shell tools. Skip simple answers, lookups, and single-step edits.
Only Main writes. Use this literal path; do not expand environment variables:

    {{TASK_LEDGER_PATH}}

Use -2, -3, etc. before .json for later unrelated tasks in this session.

The closed JSON object is {title,cwd,status,note,lines,constraints?,resume?}.
Use strings for title, absolute cwd, status and note. Optional constraints and
resume are arrays of strings. Each line is {id,outcome,source,status,evidence?},
all strings. Quote the binding request or cite the requirement in source.
Track independently testable outcomes in order.

Statuses: pending, active, blocked, done. Start pending. At most one line is
active; delegated work stays pending until Main verifies it. Done and blocked
lines require evidence. Record cancellations as blocked, not done. Keep user
constraints verbatim, and use resume only for live state that cannot be recovered.

Update at meaningful changes and before stopping. In note, give the immediate
next step, the concrete blocker with your recommendation, or the verified
outcome. Finish the task only when no line is pending or active. Do not delete
task files without permission.

On resume or context reset, reopen the intended file, including numbered tasks,
check live state, and continue the active or next pending line. When adopting an
earlier task, copy it to this session's path, preserving outcomes, status and
constraints, and prune obsolete handoff details.
