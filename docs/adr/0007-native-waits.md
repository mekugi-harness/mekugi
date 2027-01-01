# ADR-0007: One native wait interface, two lifetimes

- Status: Accepted
- Date: 2026-12-31
- Related: [ADR-0006](0006-persistent-guidance.md),
  [coordination contract](../contracts/coordination.md)

## Problem

Putting a shell session ID in a future alarm's label does not subscribe
to completion. Ending the turn allows an idle thread to unload. Its
transcript may survive but its process handle does not. A later message
then starts a new turn and the obsolete alarm can still fire.

Conversely, “check SSD writes again tomorrow” is a commitment independent
of any shell process. An unrelated question today must not erase it.

## Decision

Expose `tools.wait_for` inside `exec` on native, Gemini and ACP.
Share the schema, validation and command observer. Keep the outer
`wait` for resuming a yielded cell. Do not start a shell just to sleep.

- With no time argument, wait for all selected commands. Omitted IDs
  select this cell's uncollected handoffs. On a reviewed nonzero exit,
  return all ready results without cancelling pending commands.
  Keep ordinary idle, terminal output and safety yields.
- With explicit session IDs and `after` or `at`, wait until all finish,
  the user steers or the deadline arrives. Do not persist a command
  timer. Drop the timer when the wait returns. Preserve pending handles
  and deliver reviewed results through the existing collection path.
- With a time but no IDs, schedule a one-shot reminder in a saved main
  thread on the managed daemon. Use the existing SQLite alarm, lease,
  execution scope and receipts. A short first-person `reason` describes
  the upcoming action, not a new instruction or authority.

Keep the turn active while waiting. No provider inference is needed
during the wait. Return the tool result on the next provider request
within that turn. Explicit timed waits must not yield just because the
ordinary shell observation limit elapsed.

Steering ends the live wait. A future reminder survives independently;
its delivery falls back to idle turn admission if the original waiter
is gone. Archiving cancels pending reminders. A daemon restart can
recover a reminder but cannot restore an in-memory shell handle. Never
claim that a lost process completed successfully.

## Boundaries and verification

Gemini runs the same native handler. Its short HTTP deadline yields
the cell, not the command wait. The gateway forwards only `exec` and
`wait`. ACP has no native turn. Its connector takes one-shot reminders
from the cell result header and schedules the existing idle follow-up.
Keep receipt names so replay does not require a migration.

Test through actual Code Mode calls with scripted provider responses.
Check the turn identity, command output, steering, deadline, competing
claims and cold recovery. A second provider request is not evidence of
a second harness turn.
